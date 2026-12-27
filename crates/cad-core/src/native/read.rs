//! ネイティブ形式（`.ymc`）の読み込み。
//!
//! # 壊れた入力について
//!
//! **`panic!` / `unwrap` / スライスの直接添字を使わない。**
//! ファイルは外から来るので、途中で切れていても未知の値が入っていても
//! エラーとして返すこと。バイナリは目で見て気づけないぶん、ここが緩いと
//! クラッシュの原因になる。
//!
//! 前の版の不具合で壊れたファイルのうち、直し方が 1 つに決まるものは直して開き、警告を返す（`read/repair.rs`）。
//!
//! # 組み立て方
//!
//! `Document` のフィールドは private で、変更経路は
//! [`Command`](crate::Command) だけ（`cad-core` 全体の不変条件）。
//! **読み込みも例外にしない。** `dxf/read.rs` の `build_document` と同じ流儀で
//! `AddLayer` / `SetLayerProperties` / `AddEntities` / `CreateGroup` を順に適用し、
//! 最後に [`Document::mark_saved`] で Undo 履歴を捨てる。

mod repair;

pub use repair::{is_about_negative_radius, LEFT_NEGATIVE};

use std::path::Path;

use std::collections::BTreeMap;

use crate::command::{
    AddEntities, AddLayer, CreateGroup, DefineComponent, DefinitionContents, SetDefinitionContents,
    SetDefinitionParams, SetDrawingSettings, SetLayerProperties,
};
use crate::component::{Binding, DefinitionId, Instance, ParamDecl, Placement, Slot, Value};
use crate::dimension::{ArrowShape, DimShape, DimStyle, Dimension, TextPlace};
use crate::document::Document;
use crate::entity::{Entity, EntityId, Geometry};
use crate::error::{CadError, Result};
use crate::expr::{BinOp, Expr, Func1, Func2, ParamType, UnOp, MAX_LEVELS};
use crate::geom::tolerance::eq_len;
use crate::geom::{
    Arc, Circle, Hatch, HatchFill, HatchLine, Line, Point2, PolyVertex, Polyline, Vec2, Xline,
};
use crate::layer::{AciColor, ColorSpec, LayerId, LineType};
use crate::settings::DrawingSettings;
use crate::text::{HAlign, Text, TextAlign, VAlign};

use super::{
    color_tag, dim_flags, dim_shape, dim_text_place, expr_tag, hatch_fill, kind, layer_flags,
    linetype, option_tag, param_type, placement_flags, slot_tag, value_tag, FORMAT_VERSION, MAGIC,
    VERSION_WITH_BULGES, VERSION_WITH_COMPONENTS, VERSION_WITH_DIMENSIONS,
    VERSION_WITH_DIM_TEXT_PLACE, VERSION_WITH_HATCHES, VERSION_WITH_PARAMS, VERSION_WITH_SETTINGS,
    VERSION_WITH_TEXT,
};

/// 読み取ったレイヤ 1 件。
struct LayerRecord {
    name: String,
    color: AciColor,
    visible: bool,
    locked: bool,
    linetype: LineType,
}

/// 読み取ったエンティティ 1 件。レイヤ・グループ・定義はファイル内の添字のまま持つ。
struct EntityRecord {
    geom: GeomRecord,
    /// 範囲外なら `None`。レイヤ 0 に付け直す。
    layer_index: Option<usize>,
    color: ColorSpec,
    group_index: Option<usize>,
}

/// 読み取った図形。
///
/// インスタンスは**定義をファイル内の添字で持つ**（まだ `DefinitionId` に直せない）。
/// 定義セクションはエンティティより後ろにあり、しかも前方参照できるので、
/// 全部読み終わってから ID へ解決する 2 パス構成にする。
enum GeomRecord {
    /// インスタンス以外。そのまま使える。
    Plain(Geometry),
    /// インスタンス。定義の添字と配置・上書き。
    Instance {
        definition_index: usize,
        placement: Placement,
        overrides: BTreeMap<String, Value>,
    },
}

/// 読み取った定義 1 件。
struct DefinitionRecord {
    name: String,
    origin: Point2,
    entities: Vec<EntityRecord>,
    /// 形式 v3 以降。古い版では空。
    params: Vec<ParamDecl>,
    /// 形式 v3 以降。古い版では空。
    bindings: Vec<Binding>,
}

/// 読み取った図面の設定。形式 v6 より前のファイルでは既定値。
#[derive(Default)]
struct SettingsRecord {
    /// 現在レイヤ。書いていないか、範囲外なら `None`。
    current_layer: Option<usize>,
    drawing: DrawingSettings,
}

/// バイト列からネイティブ形式の図面を読む。直して開いたときも、そのことは伝えない。
///
/// **利用者のファイルを開くところでは [`read_with_warnings`] を使い、警告を見せること。**
///
/// # Errors
///
/// [`read_with_warnings`] と同じ。
pub fn read_from_bytes(bytes: &[u8]) -> Result<Document> {
    read_with_warnings(bytes).map(|(doc, _)| doc)
}

/// バイト列からネイティブ形式の図面を読む。壊れたところを直して開いたら、それを伝える警告も返す。
///
/// # Errors
///
/// 識別子が違う、バージョンが新しすぎる、途中で尽きている、未知のタグがある等の場合
/// [`CadError::Format`]。中身が DWG なら [`CadError::Dwg`]。図面として組み立てられない場合はその由のエラー。
pub fn read_with_warnings(bytes: &[u8]) -> Result<(Document, Vec<String>)> {
    let mut r = Reader::new(bytes);

    if crate::dxf::is_dwg(bytes) {
        return Err(CadError::Dwg);
    }
    let magic = r.take(MAGIC.len())?;
    if magic != MAGIC.as_slice() {
        return Err(r.error_at(0, "ymcad の図面ファイルではありません"));
    }

    let version = r.u32()?;
    if version > FORMAT_VERSION {
        return Err(r.error(format!(
            "新しいバージョンの ymcad で作られた図面です（形式 {version}、\
             このプログラムが読めるのは {FORMAT_VERSION} まで）"
        )));
    }

    let layer_count = r.count()?;
    let mut layers = Vec::with_capacity(layer_count.min(r.remaining()));
    for _ in 0..layer_count {
        layers.push(read_layer(&mut r)?);
    }

    let group_count = r.count()?;
    let mut groups = Vec::with_capacity(group_count.min(r.remaining()));
    for _ in 0..group_count {
        groups.push(r.string()?);
    }

    let entity_count = r.count()?;
    let mut entities = Vec::with_capacity(entity_count.min(r.remaining()));
    for _ in 0..entity_count {
        entities.push(read_entity(&mut r, version, layers.len(), groups.len())?);
    }

    // 形式 v1 にはコンポーネント定義のセクションが無い。**そこで終わり**。
    // 前半の表現は v1 と v2 で変わっていないので、分岐はこれだけで済む。
    let mut definitions: Vec<DefinitionRecord> = Vec::new();
    if version >= VERSION_WITH_COMPONENTS {
        let def_count = r.count()?;
        definitions.reserve(def_count.min(r.remaining()));
        for _ in 0..def_count {
            let name = r.string()?;
            let origin = r.point()?;
            let n = r.count()?;
            let mut inner = Vec::with_capacity(n.min(r.remaining()));
            for _ in 0..n {
                inner.push(read_entity(&mut r, version, layers.len(), groups.len())?);
            }
            // ---- 形式 v3 以降 ----
            // 追加は既存の並びの後ろにあるので、古い版は「そこで終わり」になる。
            let mut params = Vec::new();
            let mut bindings = Vec::new();
            if version >= VERSION_WITH_PARAMS {
                let np = r.count()?;
                params.reserve(np.min(r.remaining()));
                for _ in 0..np {
                    params.push(read_param(&mut r)?);
                }
                let nb = r.count()?;
                bindings.reserve(nb.min(r.remaining()));
                for _ in 0..nb {
                    let entity = r.count()?;
                    let slot = read_slot(&mut r)?;
                    let expr = read_expr(&mut r, 0)?;
                    bindings.push(Binding::new(entity, slot, expr));
                }
            }

            definitions.push(DefinitionRecord {
                name,
                origin,
                entities: inner,
                params,
                bindings,
            });
        }
    }

    let settings = if version >= VERSION_WITH_SETTINGS {
        read_settings(&mut r, version, layers.len())?
    } else {
        SettingsRecord::default()
    };

    // 定義の添字が範囲内であることを、組み立てる前にまとめて検査する。
    // 前方参照があるので、読みながらでは検査できない。
    let def_count = definitions.len();
    for rec in entities
        .iter()
        .chain(definitions.iter().flat_map(|d| d.entities.iter()))
    {
        if let GeomRecord::Instance {
            definition_index, ..
        } = &rec.geom
        {
            if *definition_index >= def_count {
                return Err(r.error(format!(
                    "コンポーネント定義の参照が範囲外です: {definition_index}（定義数 {def_count}）"
                )));
            }
        }
    }

    // **末尾でぴったり尽きること。**
    //
    // これが無いと、書き手が足したセクションを読み手が読み飛ばしても
    // 静かに通ってしまう。実際 2026-08-13 に、形式 v3 のパラメータを
    // 書いているのに読んでいない状態を、この検査が無いせいで
    // ラウンドトリップテストが見逃した（`tools/validate_ymc.py` は
    // 最初からこれを見ていた）。
    if r.remaining() != 0 {
        return Err(r.error(format!(
            "{} バイトが読み残されています（形式の解釈がずれています）",
            r.remaining()
        )));
    }

    let mut warnings = repair::repair(&groups, &mut definitions, &mut entities);
    let is_current_broken = version >= VERSION_WITH_SETTINGS && settings.current_layer.is_none();
    let doc = build_document(layers, groups, definitions, entities, &settings)?;
    if is_current_broken {
        let layers = doc.layers();
        let name = layers.get(layers.current()).map(|l| l.name.as_str());
        warnings.push(format!(
            "現在レイヤの記録が壊れていたので、レイヤ「{}」を現在レイヤにしました",
            name.unwrap_or("0")
        ));
    }
    Ok((doc, warnings))
}

/// ネイティブ形式のファイルを読む。直して開いたときも、そのことは伝えない（[`read_from_bytes`]）。
///
/// # Errors
///
/// [`read_file_with_warnings`] と同じ。
pub fn read_from_file(path: &Path) -> Result<Document> {
    read_file_with_warnings(path).map(|(doc, _)| doc)
}

/// ネイティブ形式のファイルを読む。壊れたところを直して開いたら、それを伝える警告も返す。
///
/// # Errors
///
/// ファイルが読めない場合 [`CadError::Io`]、内容が形式として成立しない場合
/// [`CadError::Format`]。
pub fn read_file_with_warnings(path: &Path) -> Result<(Document, Vec<String>)> {
    let bytes = std::fs::read(path).map_err(|e| CadError::cannot_read(&e))?;
    let (mut doc, warnings) = read_with_warnings(&bytes)?;
    doc.mark_saved(Some(path.to_path_buf()));
    Ok((doc, warnings))
}

/// 図面の設定を読む。
fn read_settings(r: &mut Reader<'_>, version: u32, layer_count: usize) -> Result<SettingsRecord> {
    let current_layer = Some(r.count()?).filter(|index| *index < layer_count);
    let dim_style = match r.u8()? {
        option_tag::NONE => None,
        option_tag::SOME => Some(read_dim_style(r, version)?),
        other => return Err(r.error(format!("寸法の見た目の有無が不正です: {other}"))),
    };
    Ok(SettingsRecord {
        current_layer,
        drawing: DrawingSettings { dim_style },
    })
}

fn read_layer(r: &mut Reader<'_>) -> Result<LayerRecord> {
    let name = r.string()?;
    let color = AciColor(r.u8()?);
    let flags = r.u8()?;
    let lt = r.u8()?;
    Ok(LayerRecord {
        name,
        color,
        visible: flags & layer_flags::VISIBLE != 0,
        locked: flags & layer_flags::LOCKED != 0,
        linetype: match lt {
            linetype::CONTINUOUS => LineType::Continuous,
            linetype::DASHED => LineType::Dashed,
            linetype::CENTER => LineType::Center,
            linetype::HIDDEN => LineType::Hidden,
            other => return Err(r.error(format!("未知の線種です: {other}"))),
        },
    })
}

fn read_entity(
    r: &mut Reader<'_>,
    version: u32,
    layer_count: usize,
    group_count: usize,
) -> Result<EntityRecord> {
    let geom = read_geometry(r, version)?;

    let layer_index = Some(r.count()?).filter(|index| *index < layer_count);

    let color = match r.u8()? {
        color_tag::BY_LAYER => ColorSpec::ByLayer,
        color_tag::ACI => ColorSpec::Aci(AciColor(r.u8()?)),
        other => return Err(r.error(format!("未知の色指定です: {other}"))),
    };

    let group_index = match r.u8()? {
        option_tag::NONE => None,
        option_tag::SOME => {
            let index = r.count()?;
            if index >= group_count {
                return Err(r.error(format!(
                    "グループの参照が範囲外です: {index}（グループ数 {group_count}）"
                )));
            }
            Some(index)
        }
        other => return Err(r.error(format!("未知のグループ指定です: {other}"))),
    };

    Ok(EntityRecord {
        geom,
        layer_index,
        color,
        group_index,
    })
}

fn read_geometry(r: &mut Reader<'_>, version: u32) -> Result<GeomRecord> {
    let tag = r.u8()?;
    match tag {
        kind::LINE => Ok(GeomRecord::Plain(Geometry::Line(Line::new(
            r.point()?,
            r.point()?,
        )))),
        kind::CIRCLE => Ok(GeomRecord::Plain(Geometry::Circle(Circle::new(
            r.point()?,
            r.f64()?,
        )))),
        kind::ARC => Ok(GeomRecord::Plain(Geometry::Arc(Arc::new(
            r.point()?,
            r.f64()?,
            r.f64()?,
            r.f64()?,
        )))),
        kind::XLINE => {
            let origin = r.point()?;
            let direction = Vec2::new(r.f64()?, r.f64()?);
            // ここで `Xline::new` を通してはいけない。中で `normalized()` が
            // 除算をやり直すため、**既に正規化済みの値が 1 ULP ずれる**
            // （例: 0.7071067811865475 → 0.7071067811865476）。
            // 往復が非可逆になり、この形式の存在理由に反する。
            //
            // 値はそのまま使い、代わりに「単位ベクトルであること」を検査して
            // 不変条件を守る。`Xline::new` は非ゼロなら何でも受け取って正規化してしまうので、
            // 壊れたファイルに対する検査としてはこちらのほうが強い。
            if !eq_len(direction.len(), 1.0) {
                return Err(r.error(format!(
                    "作図線の方向が単位ベクトルではありません（長さ {}）",
                    direction.len()
                )));
            }
            Ok(GeomRecord::Plain(Geometry::Xline(Xline {
                origin,
                direction,
            })))
        }
        kind::POLYLINE => {
            let closed = r.u8()? != 0;
            let count = r.count()?;
            let mut vertices = Vec::with_capacity(count.min(r.remaining()));
            for _ in 0..count {
                vertices.push(r.point()?);
            }
            Ok(GeomRecord::Plain(Geometry::Polyline(Polyline::new(
                vertices, closed,
            ))))
        }
        // 前の版のファイルには書かれない種類。出てきたら版か中身のどちらかが壊れている。
        kind::POLYLINE_WITH_BULGES if version >= VERSION_WITH_BULGES => {
            let closed = r.u8()? != 0;
            let count = r.count()?;
            let mut vertices = Vec::with_capacity(count.min(r.remaining()));
            for _ in 0..count {
                let point = r.point()?;
                let bulge = r.f64()?;
                // 有限でないふくらみは直線として扱われ、黙って形が変わる。
                if !bulge.is_finite() {
                    return Err(r.error("ポリラインのふくらみが有限ではありません".to_owned()));
                }
                vertices.push(PolyVertex::new(point, bulge));
            }
            Ok(GeomRecord::Plain(Geometry::Polyline(
                Polyline::with_bulges(vertices, closed),
            )))
        }
        kind::TEXT if version >= VERSION_WITH_TEXT => {
            let text = Text {
                position: r.point()?,
                height: r.f64()?,
                rotation: r.f64()?,
                align: read_align(r)?,
                width_factor: r.f64()?,
                line_spacing: r.f64()?,
                wrap_width: match r.u8()? {
                    option_tag::NONE => None,
                    option_tag::SOME => Some(r.f64()?),
                    other => return Err(r.error(format!("未知の折り返しの幅の指定です: {other}"))),
                },
                content: r.string()?,
            };
            text.validate()
                .map_err(|e| r.error(format!("文字が妥当ではありません: {e}")))?;
            Ok(GeomRecord::Plain(Geometry::Text(text)))
        }
        kind::DIMENSION if version >= VERSION_WITH_DIMENSIONS => {
            let dimension = read_dimension(r, version)?;
            dimension
                .validate_values()
                .map_err(|e| r.error(format!("寸法が妥当ではありません: {e}")))?;
            Ok(GeomRecord::Plain(Geometry::Dimension(Box::new(dimension))))
        }
        // 使えない値の塗りは、`repair` がそれだけを外す。
        kind::HATCH if version >= VERSION_WITH_HATCHES => {
            Ok(GeomRecord::Plain(Geometry::Hatch(read_hatch(r)?)))
        }
        kind::INSTANCE => {
            let definition_index = r.count()?;
            let origin = r.point()?;
            let rotation = r.f64()?;
            let scale = r.f64()?;
            let flags = r.u8()?;
            let unknown = flags & !placement_flags::FLIPPED;
            if unknown != 0 {
                return Err(r.error(format!(
                    "配置に未定義のフラグビットがあります: {unknown:#04x}"
                )));
            }
            // ファイルの中身を信用せず、`Placement` の不変条件（倍率は正の有限値）を
            // コンストラクタに検査させる。手で壊されたファイルでも不変条件を破らない。
            let placement = Placement::new(
                origin,
                rotation,
                scale,
                flags & placement_flags::FLIPPED != 0,
            )
            .map_err(|e| r.error(format!("配置が妥当ではありません: {e}")))?;

            let n = r.count()?;
            let mut overrides = BTreeMap::new();
            for _ in 0..n {
                let name = r.string()?;
                let value = match r.u8()? {
                    value_tag::NUMBER => Value::Number(r.f64()?),
                    value_tag::BOOL => Value::Bool(r.u8()? != 0),
                    value_tag::CHOICE => Value::Choice(r.string()?),
                    other => return Err(r.error(format!("未知のパラメータ値の種別です: {other}"))),
                };
                overrides.insert(name, value);
            }

            Ok(GeomRecord::Instance {
                definition_index,
                placement,
                overrides,
            })
        }
        other => Err(r.error(format!("未知の図形種別です: {other}"))),
    }
}

fn read_hatch(r: &mut Reader<'_>) -> Result<Hatch> {
    let loop_count = r.count()?;
    let mut loops = Vec::with_capacity(loop_count.min(r.remaining()));
    for _ in 0..loop_count {
        let count = r.count()?;
        let mut vertices = Vec::with_capacity(count.min(r.remaining()));
        for _ in 0..count {
            vertices.push(PolyVertex::new(r.point()?, r.f64()?));
        }
        loops.push(Polyline::with_bulges(vertices, true));
    }
    let fill = match r.u8()? {
        hatch_fill::SOLID => HatchFill::Solid,
        hatch_fill::LINES => {
            let count = r.count()?;
            let mut lines = Vec::with_capacity(count.min(r.remaining()));
            for _ in 0..count {
                let angle = r.f64()?;
                let base = r.point()?;
                let offset = Vec2::new(r.f64()?, r.f64()?);
                let dash_count = r.count()?;
                let mut dashes = Vec::with_capacity(dash_count.min(r.remaining()));
                for _ in 0..dash_count {
                    dashes.push(r.f64()?);
                }
                lines.push(HatchLine {
                    angle,
                    base,
                    offset,
                    dashes,
                });
            }
            HatchFill::Lines(lines)
        }
        other => return Err(r.error(format!("未知の塗り方です: {other}"))),
    };
    Ok(Hatch { loops, fill })
}

fn read_dimension(r: &mut Reader<'_>, version: u32) -> Result<Dimension> {
    let shape = match r.u8()? {
        dim_shape::LINEAR => DimShape::Linear {
            a: r.point()?,
            b: r.point()?,
            line_at: r.point()?,
            angle: r.option(Reader::f64)?,
        },
        dim_shape::RADIUS => DimShape::Radius {
            center: r.point()?,
            on: r.point()?,
        },
        dim_shape::DIAMETER => DimShape::Diameter {
            center: r.point()?,
            on: r.point()?,
        },
        dim_shape::ANGULAR => DimShape::Angular {
            vertex: r.point()?,
            a: r.point()?,
            b: r.point()?,
            arc_at: r.point()?,
        },
        other => return Err(r.error(format!("未知の寸法の種類です: {other}"))),
    };
    Ok(Dimension {
        shape,
        text: r.option(Reader::string)?,
        text_at: r.option(Reader::point)?,
        style: read_dim_style(r, version)?,
    })
}

fn read_dim_style(r: &mut Reader<'_>, version: u32) -> Result<DimStyle> {
    let text_height = r.f64()?;
    let arrow_size = r.f64()?;
    let ext_offset = r.f64()?;
    let ext_overrun = r.f64()?;
    let text_gap = r.f64()?;
    let scale = r.f64()?;
    let measure_factor = r.f64()?;
    let arrow = match r.u8()? {
        0 => ArrowShape::Filled,
        1 => ArrowShape::Open,
        2 => ArrowShape::Dot,
        3 => ArrowShape::Oblique,
        4 => ArrowShape::None,
        other => return Err(r.error(format!("未知の寸法の矢印です: {other}"))),
    };
    let decimals = r.u8()?;
    let angle_decimals = r.u8()?;
    let flags = r.u8()?;
    let unknown = flags & !(dim_flags::TRIM_ZEROS | dim_flags::THOUSANDS);
    if unknown != 0 {
        return Err(r.error(format!(
            "寸法に未定義のフラグビットがあります: {unknown:#04x}"
        )));
    }
    let text_place = if version >= VERSION_WITH_DIM_TEXT_PLACE {
        match r.u8()? {
            dim_text_place::ABOVE => TextPlace::Above,
            dim_text_place::BETWEEN => TextPlace::Between,
            dim_text_place::LEVEL => TextPlace::Level,
            other => return Err(r.error(format!("未知の寸法の文字の位置です: {other}"))),
        }
    } else {
        TextPlace::Above
    };
    Ok(DimStyle {
        text_height,
        arrow_size,
        arrow,
        ext_offset,
        ext_overrun,
        text_gap,
        text_place,
        scale,
        decimals,
        angle_decimals,
        trim_zeros: flags & dim_flags::TRIM_ZEROS != 0,
        thousands: flags & dim_flags::THOUSANDS != 0,
        measure_factor,
    })
}

/// 文字の揃え（横 + 3 × 縦）を読む。
fn read_align(r: &mut Reader<'_>) -> Result<TextAlign> {
    let code = r.u8()?;
    let h = match code % 3 {
        0 => HAlign::Left,
        1 => HAlign::Center,
        _ => HAlign::Right,
    };
    let v = match code / 3 {
        0 => VAlign::Top,
        1 => VAlign::Middle,
        2 => VAlign::Baseline,
        _ => return Err(r.error(format!("未知の文字の揃えです: {code}"))),
    };
    Ok(TextAlign::new(h, v))
}

/// 読み取った内容から、**コマンド経由でのみ** [`Document`] を組み立てる。
fn build_document(
    layers: Vec<LayerRecord>,
    groups: Vec<String>,
    definitions: Vec<DefinitionRecord>,
    entities: Vec<EntityRecord>,
    settings: &SettingsRecord,
) -> Result<Document> {
    let mut doc = Document::new();

    // ---- レイヤ ----------------------------------------------------------
    // ファイル内の添字 → 実際の `LayerId` の対応表。
    let mut layer_ids: Vec<LayerId> = Vec::with_capacity(layers.len());
    for rec in &layers {
        // 既にある名前なら属性だけ当てる。レイヤ `"0"` は `Document::new` が持っている。
        // 書き手は同じ名前を 2 つ書かないが、手で作ったファイルにあれば 1 つにまとめる。
        if doc.layers().by_name(&rec.name).is_none() {
            doc.apply(Box::new(AddLayer::new(rec.name.clone(), rec.color)))?;
        }
        let id = doc
            .layers()
            .by_name(&rec.name)
            .ok_or(CadError::LayerNotFound)?;
        doc.apply(Box::new(
            SetLayerProperties::new(id)
                .color(rec.color)
                .visible(rec.visible)
                .locked(rec.locked)
                .linetype(rec.linetype),
        ))?;
        layer_ids.push(id);
    }

    // ---- コンポーネント定義（2 パス） ------------------------------------
    //
    // 定義の中身は自分より後ろの定義を参照できる（前方参照）。
    // そのため **まず空の定義を全部作って ID を確定させ**、そのあと中身を入れる。
    // 1 パスでやると、まだ存在しない定義への参照を解決できない。
    let mut def_ids: Vec<DefinitionId> = Vec::with_capacity(definitions.len());
    for rec in &definitions {
        doc.apply(Box::new(DefineComponent::new(
            "YMC_LOAD",
            rec.name.clone(),
            rec.origin,
            Vec::new(),
        )))?;
        // `Document::apply` はコマンドを消費するので `created()` を読めない。
        // `AddLayer` と同じく名前で引く。
        let id = doc
            .definitions()
            .by_name(&rec.name)
            .ok_or(CadError::DefinitionNotFound)?;
        def_ids.push(id);
    }
    let mut contents = Vec::with_capacity(definitions.len());
    for (rec, id) in definitions.into_iter().zip(&def_ids) {
        // **パラメータを先に入れる。** 束縛はパラメータを参照するので、
        // 順序を逆にすると `SetDefinitionContents` の検証に落ちる。
        if !rec.params.is_empty() {
            doc.apply(Box::new(SetDefinitionParams::new(
                "YMC_LOAD", *id, rec.params,
            )))?;
        }
        contents.push(DefinitionContents {
            target: *id,
            origin: rec.origin,
            entities: build_entities(&rec.entities, &layer_ids, &def_ids)?,
            bindings: rec.bindings,
        });
    }
    doc.apply(Box::new(SetDefinitionContents::all("YMC_LOAD", contents)))?;

    // ---- エンティティ ----------------------------------------------------
    let group_of: Vec<Option<usize>> = entities.iter().map(|e| e.group_index).collect();
    let built = build_entities(&entities, &layer_ids, &def_ids)?;

    if !built.is_empty() {
        doc.apply(Box::new(AddEntities::many("YMC_LOAD", built)))?;
    }

    // ---- グループ --------------------------------------------------------
    // `AddEntities` は作った ID を返さない（`transform.rs` の各コマンドは返す）。
    // まっさらな `Document` にファイル順で 1 コマンド挿入した直後なので、
    // `ids()` の並び（スロット昇順 = 挿入順）の i 番目がファイルの i 番目に対応する。
    let ids: Vec<EntityId> = doc.entities().ids().collect();
    // 寸法の多い DXF を保存した図面には、グループが何万もある。グループごとに全部の図形を見ると、
    // 開くのに何秒もかかる。
    let mut members_of: Vec<Vec<EntityId>> = vec![Vec::new(); groups.len()];
    for (id, group) in ids.into_iter().zip(group_of) {
        if let Some(members) = group.and_then(|index| members_of.get_mut(index)) {
            members.push(id);
        }
    }
    for (name, members) in groups.iter().zip(members_of) {
        // メンバーのいないグループは `CreateGroup` が空の対象を拒否するので飛ばす。
        // 名前だけのグループを復元できないのは実害が無い（所属はエンティティ側が真実 /
        // ADR-0022 なので、メンバーが居ないグループは選択にも描画にも現れない）。
        if members.is_empty() {
            continue;
        }
        doc.apply(Box::new(CreateGroup::new(
            "YMC_LOAD",
            name.clone(),
            members,
        )))?;
    }

    // 現在レイヤは、非表示・ロック中でも保存したとおりにする（レイヤパネルで選べる）。
    let saved = settings
        .current_layer
        .and_then(|index| layer_ids.get(index));
    let current = match saved {
        Some(id) => *id,
        None => doc.layers().current_on_open(None),
    };
    doc.set_current_layer(current)?;
    doc.apply(Box::new(SetDrawingSettings::new("OPEN", settings.drawing)))?;

    // 開いた直後のファイルは Undo 履歴を持たず、未保存扱いにもしない。
    // `clear_history` を忘れると、読み込みに使ったコマンドが Undo できてしまう。
    doc.clear_history();
    doc.mark_saved(None);

    Ok(doc)
}

/// パラメータの宣言を読む。
fn read_param(r: &mut Reader<'_>) -> Result<ParamDecl> {
    let name = r.string()?;
    let ty = match r.u8()? {
        param_type::NUMBER => ParamType::Number,
        param_type::BOOL => ParamType::Bool,
        param_type::CHOICE => {
            let n = r.count()?;
            let mut options = Vec::with_capacity(n.min(r.remaining()));
            for _ in 0..n {
                options.push(r.string()?);
            }
            ParamType::Choice(options)
        }
        other => return Err(r.error(format!("未知のパラメータ型です: {other}"))),
    };
    let range = match r.u8()? {
        option_tag::NONE => None,
        option_tag::SOME => Some((r.f64()?, r.f64()?)),
        other => return Err(r.error(format!("未知の範囲指定です: {other}"))),
    };
    let default = read_expr(r, 0)?;
    Ok(ParamDecl {
        name,
        ty,
        default,
        range,
    })
}

/// 束縛のスロットを読む。
fn read_slot(r: &mut Reader<'_>) -> Result<Slot> {
    Ok(match r.u8()? {
        slot_tag::LINE_AX => Slot::LineAx,
        slot_tag::LINE_AY => Slot::LineAy,
        slot_tag::LINE_BX => Slot::LineBx,
        slot_tag::LINE_BY => Slot::LineBy,
        slot_tag::CIRCLE_CX => Slot::CircleCx,
        slot_tag::CIRCLE_CY => Slot::CircleCy,
        slot_tag::CIRCLE_R => Slot::CircleR,
        slot_tag::ARC_CX => Slot::ArcCx,
        slot_tag::ARC_CY => Slot::ArcCy,
        slot_tag::ARC_R => Slot::ArcR,
        slot_tag::ARC_START => Slot::ArcStart,
        slot_tag::ARC_END => Slot::ArcEnd,
        slot_tag::XLINE_OX => Slot::XlineOx,
        slot_tag::XLINE_OY => Slot::XlineOy,
        slot_tag::XLINE_ANGLE => Slot::XlineAngle,
        slot_tag::POLYLINE_VX => Slot::PolylineVx(r.u32()?),
        slot_tag::POLYLINE_VY => Slot::PolylineVy(r.u32()?),
        slot_tag::INSTANCE_X => Slot::InstanceX,
        slot_tag::INSTANCE_Y => Slot::InstanceY,
        slot_tag::INSTANCE_ROTATION => Slot::InstanceRotation,
        slot_tag::INSTANCE_SCALE => Slot::InstanceScale,
        slot_tag::TEXT_X => Slot::TextX,
        slot_tag::TEXT_Y => Slot::TextY,
        slot_tag::TEXT_HEIGHT => Slot::TextHeight,
        slot_tag::TEXT_ROTATION => Slot::TextRotation,
        other => return Err(r.error(format!("未知の束縛スロットです: {other}"))),
    })
}

/// パラメータの値を読む。
fn read_value(r: &mut Reader<'_>) -> Result<Value> {
    Ok(match r.u8()? {
        value_tag::NUMBER => Value::Number(r.f64()?),
        value_tag::BOOL => Value::Bool(r.u8()? != 0),
        value_tag::CHOICE => Value::Choice(r.string()?),
        other => return Err(r.error(format!("未知のパラメータ値の種別です: {other}"))),
    })
}

/// 式を前置記法から読む。
///
/// 壊れたファイルは深い入れ子として読めてしまうので、[`MAX_LEVELS`] 段で打ち切る。
/// **再帰でスタックを溢れさせないための柵。** これより深い式は、図面に入れるときにも断る。
fn read_expr(r: &mut Reader<'_>, depth: usize) -> Result<Expr> {
    if depth >= MAX_LEVELS {
        return Err(r.error("式の入れ子が深すぎます".to_owned()));
    }
    let d = depth + 1;
    Ok(match r.u8()? {
        expr_tag::LITERAL => Expr::Literal(read_value(r)?),
        expr_tag::VAR => Expr::Var(r.string()?),
        expr_tag::UNARY => {
            let op = match r.u8()? {
                0 => UnOp::Neg,
                1 => UnOp::Not,
                other => return Err(r.error(format!("未知の単項演算子です: {other}"))),
            };
            Expr::Unary(op, Box::new(read_expr(r, d)?))
        }
        expr_tag::BINARY => {
            let op = read_binop(r)?;
            let a = read_expr(r, d)?;
            let b = read_expr(r, d)?;
            Expr::Binary(op, Box::new(a), Box::new(b))
        }
        expr_tag::IF => {
            let cond = read_expr(r, d)?;
            let then = read_expr(r, d)?;
            let otherwise = read_expr(r, d)?;
            Expr::If {
                cond: Box::new(cond),
                then: Box::new(then),
                otherwise: Box::new(otherwise),
            }
        }
        expr_tag::CALL1 => {
            let f = match r.u8()? {
                0 => Func1::Sin,
                1 => Func1::Cos,
                2 => Func1::Tan,
                3 => Func1::Sqrt,
                4 => Func1::Abs,
                5 => Func1::Floor,
                6 => Func1::Ceil,
                7 => Func1::Round,
                8 => Func1::Deg,
                9 => Func1::Rad,
                other => return Err(r.error(format!("未知の関数です: {other}"))),
            };
            Expr::Call1(f, Box::new(read_expr(r, d)?))
        }
        expr_tag::CALL2 => {
            let f = match r.u8()? {
                0 => Func2::Min,
                1 => Func2::Max,
                2 => Func2::Atan2,
                3 => Func2::Pow,
                other => return Err(r.error(format!("未知の関数です: {other}"))),
            };
            let a = read_expr(r, d)?;
            let b = read_expr(r, d)?;
            Expr::Call2(f, Box::new(a), Box::new(b))
        }
        other => return Err(r.error(format!("未知の式の種別です: {other}"))),
    })
}

fn read_binop(r: &mut Reader<'_>) -> Result<BinOp> {
    Ok(match r.u8()? {
        0 => BinOp::Add,
        1 => BinOp::Sub,
        2 => BinOp::Mul,
        3 => BinOp::Div,
        4 => BinOp::Lt,
        5 => BinOp::Le,
        6 => BinOp::Gt,
        7 => BinOp::Ge,
        8 => BinOp::Eq,
        9 => BinOp::Ne,
        10 => BinOp::And,
        11 => BinOp::Or,
        other => return Err(r.error(format!("未知の二項演算子です: {other}"))),
    })
}

/// 読み取ったレコード列を [`Entity`] へ直す。
///
/// 図面直下の要素と定義の中身で同じ処理を使う。
/// 定義の添字は `read_with_warnings` で範囲を検査済み。レイヤが範囲外だったものはレイヤ 0 にする。
fn build_entities(
    records: &[EntityRecord],
    layer_ids: &[LayerId],
    def_ids: &[DefinitionId],
) -> Result<Vec<Entity>> {
    records
        .iter()
        .map(|rec| {
            let layer = rec
                .layer_index
                .and_then(|index| layer_ids.get(index).copied())
                .unwrap_or(LayerId::ZERO);
            let geom = match &rec.geom {
                GeomRecord::Plain(g) => g.clone(),
                GeomRecord::Instance {
                    definition_index,
                    placement,
                    overrides,
                } => {
                    // 添字は `read_with_warnings` で範囲を検査済み。
                    // それでも黙って別の定義を指さないよう、ここでもエラーにする。
                    let definition = def_ids
                        .get(*definition_index)
                        .copied()
                        .ok_or(CadError::DefinitionNotFound)?;
                    Geometry::Instance(Instance {
                        definition,
                        placement: *placement,
                        overrides: overrides.clone(),
                    })
                }
            };
            let mut e = Entity::new(geom, layer);
            e.color = rec.color;
            Ok(e)
        })
        .collect()
}

/// バイト列を前から読み進める小さなヘルパ。
///
/// 位置の管理とエンディアンを 1 箇所に閉じ込め、
/// **範囲外アクセスを必ずエラーにする**ためにある。
struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    /// 残りバイト数。`Vec::with_capacity` の上限に使い、
    /// 壊れた件数で巨大な確保をしないようにする。
    fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.pos)
    }

    /// 現在位置でのエラー。
    fn error(&self, message: String) -> CadError {
        self.error_at(self.pos, &message)
    }

    /// 位置を指定したエラー。
    fn error_at(&self, offset: usize, message: &str) -> CadError {
        CadError::Format {
            offset,
            message: message.to_owned(),
        }
    }

    /// `n` バイト取り出して進める。足りなければエラー。
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| self.error_at(self.pos, "長さの指定が大きすぎます"))?;
        let slice = self.bytes.get(self.pos..end).ok_or_else(|| {
            self.error_at(
                self.pos,
                &format!(
                    "ファイルが途中で終わっています（{n} バイト必要、残り {} バイト）",
                    self.remaining()
                ),
            )
        })?;
        self.pos = end;
        Ok(slice)
    }

    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> Result<u32> {
        let b = self.take(4)?;
        // `take` が 4 バイトを保証しているので、変換は必ず成功する。
        let arr: [u8; 4] = b
            .try_into()
            .map_err(|_| self.error_at(self.pos, "内部エラー: 4 バイトの取り出しに失敗しました"))?;
        Ok(u32::from_le_bytes(arr))
    }

    /// 件数・添字を読む。
    fn count(&mut self) -> Result<usize> {
        Ok(self.u32()? as usize)
    }

    fn f64(&mut self) -> Result<f64> {
        let b = self.take(8)?;
        let arr: [u8; 8] = b
            .try_into()
            .map_err(|_| self.error_at(self.pos, "内部エラー: 8 バイトの取り出しに失敗しました"))?;
        Ok(f64::from_le_bytes(arr))
    }

    fn point(&mut self) -> Result<Point2> {
        Ok(Point2::new(self.f64()?, self.f64()?))
    }

    /// 値の有無のタグと、あれば中身を読む。
    fn option<T>(&mut self, read: impl FnOnce(&mut Self) -> Result<T>) -> Result<Option<T>> {
        match self.u8()? {
            option_tag::NONE => Ok(None),
            option_tag::SOME => read(self).map(Some),
            other => Err(self.error(format!("未知の値の有無の指定です: {other}"))),
        }
    }

    /// 「長さ + UTF-8」の文字列を読む。
    fn string(&mut self) -> Result<String> {
        let len = self.count()?;
        let start = self.pos;
        let bytes = self.take(len)?;
        String::from_utf8(bytes.to_vec())
            .map_err(|_| self.error_at(start, "文字列が UTF-8 として解釈できません"))
    }
}
