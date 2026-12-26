//! 図形 ↔ JSON と、度 ↔ ラジアンの変換。
//!
//! **変換はこのモジュールの 1 か所に集める。** 道具ごとに JSON の形や角度の単位を
//! 書くと、`π/180` の掛け忘れ・掛けすぎ（`docs/PROGRESS.md` の落とし穴）や、
//! 道具によって点の書き方が違うといった食い違いが紛れ込む。
//!
//! # 約束
//!
//! | 項目 | JSON での表し方 |
//! |---|---|
//! | 点 | `{"x": 1.0, "y": 2.0}`（入力は `[1.0, 2.0]` も受け付ける） |
//! | ポリラインの頂点 | 点と同じ。次の頂点までが円弧なら `bulge`（ふくらみ）が付く（入力は `[1.0, 2.0, 0.5]` も受け付ける） |
//! | 角度 | **度**（`cad-core` の内部はラジアン） |
//! | 境界ボックス | `{"min": 点, "max": 点}`。空・無限（作図線）は `null` |
//! | 図形の種類 | `line` / `circle` / `arc` / `xline` / `polyline` / `instance` |
//! | 数値の入力 | JSON の数値か、**式の文字列**（`"100*2+5"`・`"sqrt(2)*50"`。式の中の角度は度） |
//! | 束縛の対象 | 図形の JSON の項目名（`start.x`・`radius`・`vertices[3].y` など。[`slot_name`]） |
//!
//! 数値は有限でなければならない。`NaN` や無限大は座標へ流れると図形が消えて
//! 原因が追えなくなる（設計原則 6）ので、入力の時点で止める。式の計算でも同じ
//! （0 除算・負の平方根はエラーになる）。作った図形は [`check_extent`] で大きさの上限も確かめる。

use std::collections::BTreeMap;

use cad_core::component::{Binding, ParamDecl, Placement, Slot};
use cad_core::dimension::TextPlace;
use cad_core::expr::{ParamType, Value as ParamValue};
use cad_core::geom::{Aabb, Arc, Circle, Line, Point2, PolyVertex, Polyline, Vec2, Xline};
use cad_core::geom::{Hatch, HatchFill};
use cad_core::layer::LineType;
use cad_core::text::{HAlign, TextAlign, VAlign};
use cad_core::{AciColor, ColorSpec, Definition, DimShape, Dimension, Layer};
use cad_core::{DefinitionTable, Document, Entity, EntityId, Geometry, Instance, Text};
use serde_json::{json, Map, Value};

use crate::ids::DrawingTag;

/// 図形の種類の名前（JSON の `type`）。並びは `list_entities` の説明にも使う。
pub const ENTITY_TYPES: [&str; 9] = [
    "line",
    "circle",
    "arc",
    "xline",
    "polyline",
    "instance",
    "text",
    "dimension",
    "hatch",
];

/// [`geometry_from_json`] で作れる図形の種類。文字を作る道具はまだ無い（変えることはできる）。
const CREATABLE_TYPES: [&str; 6] = ["line", "circle", "arc", "xline", "polyline", "instance"];

/// 度 → ラジアン。
///
/// 式は `cad-core` の DXF 用の変換をそのまま使う（変換式をクレートごとに書かない）。
#[must_use]
pub fn deg_to_rad(deg: f64) -> f64 {
    cad_core::dxf::deg_to_rad(deg)
}

/// ラジアン → 度。[`deg_to_rad`] の逆変換。
#[must_use]
pub fn rad_to_deg(rad: f64) -> f64 {
    cad_core::dxf::rad_to_deg(rad)
}

// ---- 数値・点・範囲 -------------------------------------------------------

/// 有限の数値を取り出す。`what` はエラーメッセージに出す項目名。
///
/// JSON の数値か、**式の文字列**（`cad-core` の式。パラメータは使えない。角度は度）を受け付ける。
/// LLM が `100*2+5` や `sqrt(2)*50` を自分で計算して丸めずに済むように（ADR-0031: パラメータは
/// テキストの式）。式は空の環境で計算し、数値にならない（真偽・選択肢）ものは拒む。
///
/// # Errors
///
/// 数値でも文字列でもない・式として読めない・計算できない・有限でない場合。
pub fn number_from_json(v: &Value, what: &str) -> Result<f64, String> {
    let n = match v {
        Value::Number(_) => v
            .as_f64()
            .ok_or_else(|| format!("{what} は数値で指定してください（受け取った値: {v}）"))?,
        Value::String(src) => eval_number(src, what)?,
        _ => {
            return Err(format!(
                "{what} は数値か式の文字列で指定してください（受け取った値: {v}）"
            ))
        }
    };
    if n.is_finite() {
        Ok(n)
    } else {
        Err(format!("{what} が有限の数値ではありません"))
    }
}

/// 式の文字列を数値にする（[`number_from_json`] の文字列の場合）。
fn eval_number(src: &str, what: &str) -> Result<f64, String> {
    use cad_core::expr::{eval, parse, Env};
    if src.len() > crate::limits::MAX_EXPR_BYTES {
        return Err(format!(
            "{what} の式が長すぎます（上限 {} バイト）",
            crate::limits::MAX_EXPR_BYTES
        ));
    }
    let expr = parse(src).map_err(|e| format!("{what} の式 {src:?} を読めません: {e}"))?;
    match eval(&expr, &Env::new()) {
        Ok(ParamValue::Number(n)) => Ok(n),
        Ok(other) => Err(format!(
            "{what} の式 {src:?} の値が数値ではありません（{}）",
            other.type_name()
        )),
        Err(e) => Err(format!(
            "{what} の式 {src:?} を計算できません: {e}（ここではパラメータは使えません）"
        )),
    }
}

/// 点を JSON にする。
#[must_use]
pub fn point_to_json(p: Point2) -> Value {
    json!({ "x": p.x, "y": p.y })
}

/// 点を JSON から読む。`{"x": .., "y": ..}` と `[x, y]` を受け付ける。
///
/// # Errors
///
/// 形が違う・数値が有限でない場合。
pub fn point_from_json(v: &Value, what: &str) -> Result<Point2, String> {
    match v {
        Value::Object(m) => {
            if let Some(extra) = m.keys().find(|k| *k != "x" && *k != "y") {
                return Err(format!(
                    "{what} に不明な項目 {extra} があります（x と y だけ）"
                ));
            }
            point_from_fields(m, what)
        }
        Value::Array(a) if a.len() == 2 => Ok(Point2::new(
            number_from_json(&a[0], &format!("{what}[0]"))?,
            number_from_json(&a[1], &format!("{what}[1]"))?,
        )),
        _ => Err(format!(
            "{what} は {{\"x\": 数値, \"y\": 数値}} か [x, y] で指定してください"
        )),
    }
}

/// `x` と `y` から点を作る。
fn point_from_fields(m: &Map<String, Value>, what: &str) -> Result<Point2, String> {
    let get = |key: &str| {
        let v = m
            .get(key)
            .ok_or_else(|| format!("{what} に {key} がありません"))?;
        number_from_json(v, &format!("{what}.{key}"))
    };
    Ok(Point2::new(get("x")?, get("y")?))
}

/// ポリラインの頂点を JSON にする。`bulge` は円弧の区間の始まりの頂点にだけ付ける
/// （直線だけのポリラインの出力は、ただの点の列）。
fn vertex_to_json(v: &PolyVertex) -> Value {
    let mut out = point_to_json(v.point);
    if v.bulge != 0.0 {
        out["bulge"] = json!(v.bulge);
    }
    out
}

/// ポリラインの頂点を JSON から読む。[`point_from_json`] の書き方に、ふくらみ（`bulge`。配列なら
/// 3 つ目）を足せる。書いていなければ `None`。
fn vertex_from_json(v: &Value, what: &str) -> Result<(Point2, Option<f64>), String> {
    let (point, bulge) = match v {
        Value::Object(m) => {
            if let Some(extra) = m
                .keys()
                .find(|k| !["x", "y", "bulge"].contains(&k.as_str()))
            {
                return Err(format!(
                    "{what} に不明な項目 {extra} があります（x・y・bulge だけ）"
                ));
            }
            (point_from_fields(m, what)?, m.get("bulge"))
        }
        Value::Array(a) if a.len() == 3 => {
            let xy = Value::Array(a[..2].to_vec());
            (point_from_json(&xy, what)?, Some(&a[2]))
        }
        Value::Array(a) if a.len() == 2 => (point_from_json(v, what)?, None),
        _ => {
            return Err(format!(
                "{what} は {{\"x\": 数値, \"y\": 数値}} か [x, y] で指定してください（次の頂点までが円弧なら bulge を足す）"
            ))
        }
    };
    let bulge = bulge
        .map(|b| number_from_json(b, &format!("{what}.bulge")))
        .transpose()?;
    Ok((point, bulge))
}

/// 境界ボックスを JSON にする。空（図形が無い）と無限（作図線）は `null`。
#[must_use]
pub fn aabb_to_json(b: Aabb) -> Value {
    let finite = [b.min.x, b.min.y, b.max.x, b.max.y]
        .iter()
        .all(|v| v.is_finite());
    if b.is_empty() || !finite {
        return Value::Null;
    }
    json!({ "min": point_to_json(b.min), "max": point_to_json(b.max) })
}

/// 境界ボックスを JSON から読む。`{"min": 点, "max": 点}`。角の大小は入れ替わっていてもよい。
///
/// # Errors
///
/// 形が違う・数値が有限でない場合。
pub fn aabb_from_json(v: &Value, what: &str) -> Result<Aabb, String> {
    let m = v
        .as_object()
        .ok_or_else(|| format!("{what} は {{\"min\": 点, \"max\": 点}} で指定してください"))?;
    if let Some(extra) = m.keys().find(|k| *k != "min" && *k != "max") {
        return Err(format!(
            "{what} に不明な項目 {extra} があります（min と max だけ）"
        ));
    }
    let min = m
        .get("min")
        .ok_or_else(|| format!("{what} に min がありません"))?;
    let max = m
        .get("max")
        .ok_or_else(|| format!("{what} に max がありません"))?;
    Ok(Aabb::new(
        point_from_json(min, &format!("{what}.min"))?,
        point_from_json(max, &format!("{what}.max"))?,
    ))
}

// ---- 図形 -----------------------------------------------------------------

/// 図形の種類の名前（[`ENTITY_TYPES`] のどれか）。
#[must_use]
pub fn geometry_type(g: &Geometry) -> &'static str {
    match g {
        Geometry::Line(_) => "line",
        Geometry::Circle(_) => "circle",
        Geometry::Arc(_) => "arc",
        Geometry::Xline(_) => "xline",
        Geometry::Polyline(_) => "polyline",
        Geometry::Instance(_) => "instance",
        Geometry::Text(_) => "text",
        Geometry::Dimension(_) => "dimension",
        Geometry::Hatch(_) => "hatch",
    }
}

/// パラメータの値を JSON にする。
#[must_use]
pub fn param_value_to_json(v: &ParamValue) -> Value {
    match v {
        ParamValue::Number(n) => json!(n),
        ParamValue::Bool(b) => json!(b),
        ParamValue::Choice(c) => json!(c),
    }
}

/// 図形の形を JSON にする（`type` と形の項目）。角度は度。
#[must_use]
pub fn geometry_to_json(g: &Geometry, defs: &DefinitionTable) -> Value {
    let body = match g {
        Geometry::Line(l) => json!({ "start": point_to_json(l.a), "end": point_to_json(l.b) }),
        Geometry::Circle(c) => json!({ "center": point_to_json(c.center), "radius": c.radius }),
        Geometry::Arc(a) => json!({
            "center": point_to_json(a.center),
            "radius": a.radius,
            "start_angle": rad_to_deg(a.start_angle),
            "end_angle": rad_to_deg(a.end_angle),
        }),
        Geometry::Xline(x) => json!({
            "origin": point_to_json(x.origin),
            "angle": rad_to_deg(x.angle()),
            "direction": { "x": x.direction.x, "y": x.direction.y },
        }),
        Geometry::Polyline(p) => json!({
            "vertices": p.vertices.iter().map(vertex_to_json).collect::<Vec<_>>(),
            "closed": p.closed,
        }),
        Geometry::Instance(i) => {
            let overrides: Map<String, Value> = i
                .overrides
                .iter()
                .map(|(k, v)| (k.clone(), param_value_to_json(v)))
                .collect();
            json!({
                "component": defs.get(i.definition).map(|d| d.name.as_str()),
                "origin": point_to_json(i.placement.origin),
                "rotation": rad_to_deg(i.placement.rotation),
                "scale": i.placement.scale,
                "flipped": i.placement.flipped,
                "overrides": overrides,
            })
        }
        Geometry::Text(t) => json!({
            "position": point_to_json(t.position),
            "height": t.height,
            "rotation": rad_to_deg(t.rotation),
            "content": t.content,
            "h_align": h_align_name(t.align.h),
            "v_align": v_align_name(t.align.v),
            "width_factor": t.width_factor,
            "line_spacing": t.line_spacing,
            "wrap_width": t.wrap_width,
        }),
        Geometry::Dimension(d) => dimension_to_json(d),
        Geometry::Hatch(h) => hatch_to_json(h),
    };
    let mut out = Map::new();
    out.insert("type".into(), json!(geometry_type(g)));
    if let Value::Object(m) = body {
        out.extend(m);
    }
    Value::Object(out)
}

/// 塗りの、輪・面積・模様。模様の線の束は、先頭のものの角度と間隔だけを出す。
fn hatch_to_json(h: &Hatch) -> Value {
    let ring = |l: &Polyline| l.vertices.iter().map(vertex_to_json).collect::<Vec<_>>();
    let mut out = json!({
        "fill": match h.fill {
            HatchFill::Solid => "solid",
            HatchFill::Lines(_) => "pattern",
        },
        "area": h.area(),
        "perimeter": h.perimeter(),
        "loops": h.loops.iter().map(ring).collect::<Vec<_>>(),
    });
    if let Some((angle, spacing)) = h.pattern() {
        out["pattern_angle"] = json!(rad_to_deg(angle));
        out["pattern_spacing"] = json!(spacing);
    }
    out
}

/// 寸法の文字の位置の名前。`add_dimension` が受け取るものと同じ。
pub fn text_place_name(place: TextPlace) -> &'static str {
    match place {
        TextPlace::Above => "above",
        TextPlace::Between => "between",
        TextPlace::Level => "level",
    }
}

/// 寸法の、測るもの・値・測る点・見た目。
fn dimension_to_json(d: &Dimension) -> Value {
    let mut out = match d.shape {
        DimShape::Linear {
            a,
            b,
            angle,
            line_at,
        } => json!({
            "measures": "length",
            "start": point_to_json(a),
            "end": point_to_json(b),
            "angle": angle.map(rad_to_deg),
            "line_at": point_to_json(line_at),
        }),
        DimShape::Radius { center, on } => json!({
            "measures": "radius",
            "center": point_to_json(center),
            "on": point_to_json(on),
        }),
        DimShape::Diameter { center, on } => json!({
            "measures": "diameter",
            "center": point_to_json(center),
            "on": point_to_json(on),
        }),
        DimShape::Angular {
            vertex,
            a,
            b,
            arc_at,
        } => json!({
            "measures": "angle",
            "vertex": point_to_json(vertex),
            "start": point_to_json(a),
            "end": point_to_json(b),
            "arc_at": point_to_json(arc_at),
        }),
    };
    let value = match d.shape {
        DimShape::Angular { .. } => rad_to_deg(d.measured()),
        _ => d.measured() * d.style.measure_factor,
    };
    out["value"] = json!(value);
    out["label"] = json!(d.label());
    out["template"] = json!(d.text);
    out["text_at"] = json!(d.text_at.map(point_to_json));
    out["text_place"] = json!(text_place_name(d.style.text_place));
    out["scale"] = json!(d.style.scale);
    out["measure_factor"] = json!(d.style.measure_factor);
    out["text_height"] = json!(d.style.text_height * d.style.scale);
    out
}

/// 図形を JSON から読む。[`geometry_to_json`] の逆。
///
/// 別の書き方も受け付ける（作図の道具のため）:
///
/// | 種類 | 書き方 |
/// |---|---|
/// | 円弧 | `center`・`radius`・`start_angle`・`end_angle`（度、反時計回り）か、3 点 `start`・`through`・`end` |
/// | 作図線 | `origin` と、`angle`（度）・`direction`・`through`（もう 1 つの通過点）のどれか |
/// | ポリライン | `vertices` の頂点に `bulge` を付けると、次の頂点までが円弧になる（省けば直線） |
///
/// 作図線の `angle` と `direction` が両方あれば `direction` を使い、`angle` と食い違えば拒む
/// （[`geometry_to_json`] は両方を出すので、出力をそのまま渡せる）。
///
/// インスタンスの `overrides`（パラメータの上書き）も読む（[`geometry_to_json`] の出力をそのまま
/// 渡せるように）。**型と範囲はここでは確かめない**。上書きを変える経路は `set_instance_params`
/// （`SetInstanceOverride`）で、`ReplaceGeometries` は上書きが元と違えば拒む（ADR-0040）。
/// `define_component` の `entities` で入れ子にするときは、道具の側で宣言に合うか確かめる。
///
/// 組み立てた図形は `Geometry::validate` に通す（長さ 0 の線分・半径 0 の円などを拒む）。
///
/// # Errors
///
/// 形が違う・数値が有限でない・図形として成立しない・コンポーネントが無い場合。
pub fn geometry_from_json(v: &Value, defs: &DefinitionTable) -> Result<Geometry, String> {
    let m = v
        .as_object()
        .ok_or_else(|| "図形はオブジェクトで指定してください".to_owned())?;
    let ty = m.get("type").and_then(Value::as_str).ok_or_else(|| {
        format!(
            "図形の type がありません（{}）",
            CREATABLE_TYPES.join(" / ")
        )
    })?;
    let get = |key: &str| {
        m.get(key)
            .ok_or_else(|| format!("{ty} に {key} がありません"))
    };
    let allowed: &[&str] = match ty {
        "line" => &["type", "start", "end"],
        "circle" => &["type", "center", "radius"],
        "arc" => &[
            "type",
            "center",
            "radius",
            "start_angle",
            "end_angle",
            "start",
            "through",
            "end",
        ],
        "xline" => &["type", "origin", "angle", "direction", "through"],
        "polyline" => &["type", "vertices", "closed"],
        "instance" => &[
            "type",
            "component",
            "origin",
            "rotation",
            "scale",
            "flipped",
            "overrides",
        ],
        "text" => {
            return Err(
                "文字を新しく作ることはまだできません（図面にある文字を動かす・modify_entities で変えることはできます）"
                    .to_owned(),
            )
        }
        other => {
            return Err(format!(
                "図形の種類 {other} は扱えません（{}）",
                CREATABLE_TYPES.join(" / ")
            ))
        }
    };
    if let Some(extra) = m.keys().find(|k| !allowed.contains(&k.as_str())) {
        return Err(format!(
            "{ty} に不明な項目 {extra} があります（使えるのは {}）",
            allowed.join(", ")
        ));
    }

    let geom = match ty {
        "line" => Geometry::Line(Line::new(
            point_from_json(get("start")?, "start")?,
            point_from_json(get("end")?, "end")?,
        )),
        "circle" => Geometry::Circle(Circle::new(
            point_from_json(get("center")?, "center")?,
            number_from_json(get("radius")?, "radius")?,
        )),
        "arc" => {
            let by_points = ["start", "through", "end"];
            let by_center = ["center", "radius", "start_angle", "end_angle"];
            let has = |keys: &[&str]| keys.iter().any(|k| m.contains_key(*k));
            if has(&by_points) {
                if has(&by_center) {
                    return Err(
                        "arc は center・radius・start_angle・end_angle か、3 点 start・through・end のどちらか一方で指定してください"
                            .to_owned(),
                    );
                }
                let start = point_from_json(get("start")?, "start")?;
                let through = point_from_json(get("through")?, "through")?;
                let end = point_from_json(get("end")?, "end")?;
                let arc = Arc::from_3_points(start, through, end).ok_or_else(|| {
                    "arc の 3 点（start・through・end）が一直線上にあるか重なっていて、円弧になりません"
                        .to_owned()
                })?;
                Geometry::Arc(arc)
            } else {
                Geometry::Arc(Arc::new(
                    point_from_json(get("center")?, "center")?,
                    number_from_json(get("radius")?, "radius")?,
                    deg_to_rad(number_from_json(get("start_angle")?, "start_angle")?),
                    deg_to_rad(number_from_json(get("end_angle")?, "end_angle")?),
                ))
            }
        }
        "xline" => {
            let origin = point_from_json(get("origin")?, "origin")?;
            if let Some(t) = m.get("through") {
                if m.contains_key("angle") || m.contains_key("direction") {
                    return Err(
                        "xline の向きは angle・direction・through のどれか 1 つで指定してください"
                            .to_owned(),
                    );
                }
                let through = point_from_json(t, "through")?;
                let x = Xline::through(origin, through)
                    .ok_or_else(|| "xline の origin と through が同じ点です".to_owned())?;
                let g = Geometry::Xline(x);
                g.validate().map_err(|e| e.to_string())?;
                return Ok(g);
            }
            let xline = match (m.get("angle"), m.get("direction")) {
                (Some(a), None) => Some(Xline::at_angle(
                    origin,
                    deg_to_rad(number_from_json(a, "angle")?),
                )),
                (angle, Some(d)) => {
                    let d = point_from_json(d, "direction")?;
                    let x = Xline::new(origin, Vec2::new(d.x, d.y));
                    // 両方あるとき（get_entities の出力をそのまま渡したとき）は、食い違わないこと。
                    if let (Some(a), Some(x)) = (angle, &x) {
                        let a = deg_to_rad(number_from_json(a, "angle")?);
                        if !cad_core::geom::tolerance::eq_angle(
                            cad_core::geom::tolerance::wrap_2pi(a),
                            cad_core::geom::tolerance::wrap_2pi(x.angle()),
                        ) {
                            return Err("xline の angle と direction が食い違っています".to_owned());
                        }
                    }
                    x
                }
                (None, None) => {
                    return Err(
                        "xline は angle（度）・direction・through のどれかで向きを指定してください"
                            .to_owned(),
                    )
                }
            };
            Geometry::Xline(xline.ok_or_else(|| "xline の向きが長さ 0 です".to_owned())?)
        }
        "polyline" => {
            let vertices = vertices_from_json(get("vertices")?)?;
            let closed = match m.get("closed") {
                None => false,
                Some(c) => c
                    .as_bool()
                    .ok_or_else(|| "polyline の closed は真偽で指定してください".to_owned())?,
            };
            Geometry::Polyline(polyline_from_vertices(&vertices, closed, &[])?)
        }
        "instance" => {
            let name = get("component")?.as_str().ok_or_else(|| {
                "instance の component はコンポーネント名で指定してください".to_owned()
            })?;
            let definition = defs
                .by_name(name)
                .ok_or_else(|| format!("コンポーネント {name} がありません"))?;
            let origin = point_from_json(get("origin")?, "origin")?;
            let rotation = match m.get("rotation") {
                None => 0.0,
                Some(r) => deg_to_rad(number_from_json(r, "rotation")?),
            };
            let scale = match m.get("scale") {
                None => 1.0,
                Some(s) => number_from_json(s, "scale")?,
            };
            let flipped = match m.get("flipped") {
                None => false,
                Some(f) => f
                    .as_bool()
                    .ok_or_else(|| "instance の flipped は真偽で指定してください".to_owned())?,
            };
            let placement =
                Placement::new(origin, rotation, scale, flipped).map_err(|e| e.to_string())?;
            let mut instance = Instance::new(definition, placement);
            if let Some(o) = m.get("overrides") {
                instance.overrides = overrides_from_json(o)?;
            }
            Geometry::Instance(instance)
        }
        _ => unreachable!("種類は上で絞り込み済み"),
    };
    geom.validate().map_err(|e| e.to_string())?;
    Ok(geom)
}

/// 既存の図形の、`set` に書いた項目だけを変えた形を作る（`modify_entities`）。
///
/// **書かなかった項目は元の値をそのまま使う**（度 ↔ ラジアンの往復もしないので、変えない項目は
/// ビット単位で元のまま）。項目名と書き方は [`geometry_from_json`] と同じで、別の書き方
/// （円弧の 3 点・作図線の `through`）も使える。`type` は書いてもよいが、元と同じでなければ拒む。
/// ポリラインの `vertices` は頂点を全部書くが、`bulge` を書いていない頂点のふくらみは元の値のまま
/// （頂点だけを動かしたつもりで弧が直線になるのを防ぐ。直線に戻すときは `0` と書く）。
///
/// 変えられないもの（`ReplaceGeometries` の約束。ADR-0040）は、ここで分かりやすい説明で拒む:
/// 種類・ポリラインの頂点の数・インスタンスの参照する定義・インスタンスのパラメータの上書き。
///
/// 作った形は `Geometry::validate` に通す。大きさの上限（[`check_extent`]）は呼び出し側で見る。
///
/// # Errors
///
/// 知らない項目・変えられない項目・形として成立しない場合。
pub fn apply_fields(
    current: &Geometry,
    set: &Map<String, Value>,
    defs: &DefinitionTable,
) -> Result<Geometry, String> {
    let ty = geometry_type(current);
    if let Some(t) = set.get("type") {
        if t.as_str() != Some(ty) {
            return Err(format!(
                "図形の種類は変えられません（いまは {ty}）。種類を変えるなら delete_entities と add_entities で作り直してください（ID は変わります）"
            ));
        }
    }
    let allowed: &[&str] = match current {
        Geometry::Line(_) => &["type", "start", "end"],
        Geometry::Circle(_) => &["type", "center", "radius"],
        Geometry::Arc(_) => &[
            "type",
            "center",
            "radius",
            "start_angle",
            "end_angle",
            "start",
            "through",
            "end",
        ],
        Geometry::Xline(_) => &["type", "origin", "angle", "direction", "through"],
        Geometry::Polyline(_) => &["type", "vertices", "closed"],
        Geometry::Instance(_) => &[
            "type",
            "component",
            "origin",
            "rotation",
            "scale",
            "flipped",
            "overrides",
        ],
        Geometry::Text(_) => &[
            "type",
            "position",
            "height",
            "rotation",
            "content",
            "h_align",
            "v_align",
            "width_factor",
            "line_spacing",
            "wrap_width",
        ],
        Geometry::Dimension(_) => return Err(DIMENSION_IS_READ_ONLY.to_owned()),
        Geometry::Hatch(_) => return Err(HATCH_IS_READ_ONLY.to_owned()),
    };
    if let Some(extra) = set.keys().find(|k| !allowed.contains(&k.as_str())) {
        return Err(format!(
            "{ty} に不明な項目 {extra} があります（使えるのは {}）",
            allowed.join(", ")
        ));
    }
    // いまの値と同じ JSON を渡された項目は「変えない」として扱い、元の値をそのまま使う。
    // 度で出した角度を読み戻すとラジアンの最後のビットがずれうるので、get_entities の出力を
    // そのまま渡し返しても形が 1 ビットも変わらないように（JSON の数値自体は float_roundtrip で正確に読む）。
    let now = geometry_to_json(current, defs);
    let changed: Map<String, Value> = set
        .iter()
        .filter(|(k, v)| now.get(k.as_str()) != Some(*v))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let set = &changed;
    let point = |key: &str, old: Point2| match set.get(key) {
        None => Ok(old),
        Some(v) => point_from_json(v, key),
    };
    let number = |key: &str, old: f64| match set.get(key) {
        None => Ok(old),
        Some(v) => number_from_json(v, key),
    };
    let angle = |key: &str, old_rad: f64| match set.get(key) {
        None => Ok(old_rad),
        Some(v) => number_from_json(v, key).map(deg_to_rad),
    };
    let flag = |key: &str, old: bool| match set.get(key) {
        None => Ok(old),
        Some(v) => v
            .as_bool()
            .ok_or_else(|| format!("{ty} の {key} は true か false で指定してください")),
    };

    let geom = match current {
        Geometry::Line(l) => Geometry::Line(Line::new(point("start", l.a)?, point("end", l.b)?)),
        Geometry::Circle(c) => Geometry::Circle(Circle::new(
            point("center", c.center)?,
            number("radius", c.radius)?,
        )),
        Geometry::Arc(a) => {
            let by_points = ["start", "through", "end"];
            if by_points.iter().any(|k| set.contains_key(*k)) {
                // 3 点で書くなら丸ごと置き換える（一部の点だけでは形が決まらない）。
                let mut whole = set.clone();
                whole.insert("type".into(), json!("arc"));
                geometry_from_json(&Value::Object(whole), defs)?
            } else {
                Geometry::Arc(Arc::new(
                    point("center", a.center)?,
                    number("radius", a.radius)?,
                    angle("start_angle", a.start_angle)?,
                    angle("end_angle", a.end_angle)?,
                ))
            }
        }
        Geometry::Xline(x) => {
            let keeps_direction = !["angle", "direction", "through"]
                .iter()
                .any(|k| set.contains_key(*k));
            if keeps_direction {
                Geometry::Xline(Xline {
                    origin: point("origin", x.origin)?,
                    direction: x.direction,
                })
            } else {
                let mut whole = set.clone();
                whole.insert("type".into(), json!("xline"));
                whole
                    .entry("origin")
                    .or_insert_with(|| point_to_json(x.origin));
                geometry_from_json(&Value::Object(whole), defs)?
            }
        }
        Geometry::Polyline(p) => {
            let closed = flag("closed", p.closed)?;
            match set.get("vertices") {
                None => Geometry::Polyline(p.clone().with_closed(closed)),
                Some(v) => {
                    let vertices = vertices_from_json(v)?;
                    if vertices.len() != p.vertices.len() {
                        return Err(format!(
                            "ポリラインの頂点の数は変えられません（いまは {} 個、指定は {} 個）。\
                             数を変えるなら delete_entities と add_entities で作り直してください（ID は変わります）",
                            p.vertices.len(),
                            vertices.len()
                        ));
                    }
                    Geometry::Polyline(polyline_from_vertices(&vertices, closed, &p.vertices)?)
                }
            }
        }
        Geometry::Instance(i) => {
            if let Some(c) = set.get("component") {
                let now = defs.get(i.definition).map(|d| d.name.as_str());
                if c.as_str() != now {
                    return Err(
                        "インスタンスの参照するコンポーネントは変えられません（別のコンポーネントにするなら delete_entities で消して insert_component で置き直してください。ID は変わります）"
                            .to_owned(),
                    );
                }
            }
            if let Some(o) = set.get("overrides") {
                if overrides_from_json(o)? != i.overrides {
                    return Err(
                        "インスタンスのパラメータ（overrides）は modify_entities では変えられません。\
                         set_instance_params{id, values: {名前: 値}} で変えてください（null で既定値に戻す）。\
                         同じ値を渡し返すのはかまいません（get_entities の出力をそのまま使えるように）"
                            .to_owned(),
                    );
                }
            }
            let pl = i.placement;
            let placement = Placement::new(
                point("origin", pl.origin)?,
                angle("rotation", pl.rotation)?,
                number("scale", pl.scale)?,
                flag("flipped", pl.flipped)?,
            )
            .map_err(|e| e.to_string())?;
            Geometry::Instance(i.with_placement(placement))
        }
        Geometry::Dimension(_) => return Err(DIMENSION_IS_READ_ONLY.to_owned()),
        Geometry::Hatch(_) => return Err(HATCH_IS_READ_ONLY.to_owned()),
        Geometry::Text(t) => Geometry::Text(Text {
            position: point("position", t.position)?,
            height: number("height", t.height)?,
            rotation: angle("rotation", t.rotation)?,
            align: TextAlign {
                h: match set.get("h_align") {
                    None => t.align.h,
                    Some(v) => named(v, "h_align", &H_ALIGNS, h_align_name)?,
                },
                v: match set.get("v_align") {
                    None => t.align.v,
                    Some(v) => named(v, "v_align", &V_ALIGNS, v_align_name)?,
                },
            },
            width_factor: number("width_factor", t.width_factor)?,
            line_spacing: number("line_spacing", t.line_spacing)?,
            wrap_width: match set.get("wrap_width") {
                None => t.wrap_width,
                Some(Value::Null) => None,
                Some(v) => Some(number_from_json(v, "wrap_width")?),
            },
            content: match set.get("content") {
                None => t.content.clone(),
                Some(v) => content_from_json(v, &t.content)?,
            },
        }),
    };
    geom.validate().map_err(|e| e.to_string())?;
    Ok(geom)
}

const DIMENSION_IS_READ_ONLY: &str =
    "寸法（dimension）は、ここからは変えられません（読むこと・動かすこと・消すことはできます）";

const HATCH_IS_READ_ONLY: &str =
    "塗り（hatch）は、ここからは変えられません（読むこと・動かすこと・消すことはできます）";

/// 文字の中身を読む。長さに上限（[`crate::limits::MAX_TEXT_CHARS`]）。いまの中身 `current` のままなら
/// 長くてもよい（読んだ JSON をそのまま渡し返せるように）。
fn content_from_json(v: &Value, current: &str) -> Result<String, String> {
    let content = v
        .as_str()
        .ok_or_else(|| "text の content は文字列で指定してください".to_owned())?;
    let max = crate::limits::MAX_TEXT_CHARS;
    if content != current && content.chars().nth(max).is_some() {
        return Err(format!("text の content が長すぎます（上限 {max} 文字）"));
    }
    Ok(content.to_owned())
}

const H_ALIGNS: [HAlign; 3] = [HAlign::Left, HAlign::Center, HAlign::Right];
const V_ALIGNS: [VAlign; 3] = [VAlign::Top, VAlign::Middle, VAlign::Baseline];

fn h_align_name(h: HAlign) -> &'static str {
    match h {
        HAlign::Left => "left",
        HAlign::Center => "center",
        HAlign::Right => "right",
    }
}

fn v_align_name(v: VAlign) -> &'static str {
    match v {
        VAlign::Top => "top",
        VAlign::Middle => "middle",
        VAlign::Baseline => "baseline",
    }
}

/// `all` のうち、名前が `v` のもの。
fn named<T: Copy>(
    v: &Value,
    key: &str,
    all: &[T],
    name: fn(T) -> &'static str,
) -> Result<T, String> {
    let found = v
        .as_str()
        .and_then(|wanted| all.iter().copied().find(|a| name(*a) == wanted));
    found.ok_or_else(|| {
        let names: Vec<&str> = all.iter().map(|a| name(*a)).collect();
        format!(
            "text の {key} は {} のどれかで指定してください",
            names.join(" / ")
        )
    })
}

/// 読んだ頂点からポリラインを作る。`bulge` を書いていない頂点は、`current`（いまの頂点。新しく作る
/// ときは空）の値を保つ。
///
/// # Errors
///
/// 開いたポリラインの最後の頂点に `bulge` を書いたとき。次の頂点が無いので使い道が無く、黙って捨てると
/// 「閉じ忘れ」に気付けない。
fn polyline_from_vertices(
    vertices: &[(Point2, Option<f64>)],
    closed: bool,
    current: &[PolyVertex],
) -> Result<Polyline, String> {
    if !closed && matches!(vertices.last(), Some((_, Some(bulge))) if *bulge != 0.0) {
        return Err(
            "開いた polyline の最後の頂点に bulge があります（次の頂点までの区間のふくらみなので使われません。最後の頂点から先頭へ円弧で閉じるなら closed を true にしてください）"
                .to_owned(),
        );
    }
    let vertices = vertices
        .iter()
        .enumerate()
        .map(|(i, (point, bulge))| {
            let kept = current.get(i).map_or(0.0, |v| v.bulge);
            PolyVertex::new(*point, bulge.unwrap_or(kept))
        })
        .collect();
    Ok(Polyline::with_bulges(vertices, closed))
}

/// ポリラインの頂点の配列を読む。数に上限（[`crate::limits::MAX_POLYLINE_VERTICES`]）。
fn vertices_from_json(v: &Value) -> Result<Vec<(Point2, Option<f64>)>, String> {
    let list = v
        .as_array()
        .ok_or_else(|| "polyline の vertices は点の配列で指定してください".to_owned())?;
    if list.len() > crate::limits::MAX_POLYLINE_VERTICES {
        return Err(format!(
            "polyline の頂点が多すぎます（上限 {} 個）",
            crate::limits::MAX_POLYLINE_VERTICES
        ));
    }
    list.iter()
        .enumerate()
        .map(|(i, p)| vertex_from_json(p, &format!("vertices[{i}]")))
        .collect()
}

/// インスタンスのパラメータの上書きを JSON から読む。数値・真偽・選択肢（文字列）。
///
/// **文字列は選択肢として読む**（式としては計算しない）。上書きの値は式ではなく値なので。
fn overrides_from_json(v: &Value) -> Result<BTreeMap<String, ParamValue>, String> {
    let m = v.as_object().ok_or_else(|| {
        "instance の overrides は {パラメータ名: 値} のオブジェクトで指定してください".to_owned()
    })?;
    m.iter()
        .map(|(k, v)| {
            let value = match v {
                Value::Bool(b) => ParamValue::Bool(*b),
                Value::String(c) => ParamValue::Choice(c.clone()),
                Value::Number(_) => {
                    ParamValue::Number(number_from_json(v, &format!("overrides.{k}"))?)
                }
                _ => {
                    return Err(format!(
                        "overrides.{k} は数値・真偽・選択肢の文字列で指定してください"
                    ))
                }
            };
            Ok((k.clone(), value))
        })
        .collect()
}

/// 図形の大きさが上限（[`crate::limits::MAX_COORDINATE`]）の内か確かめる。
///
/// `Geometry::validate` は有限かどうかしか見ないので、`1e300` の座標や、変形した結果
/// 桁あふれ寸前の図形は通ってしまう。描画・スナップ・トレランスの計算が成り立たない大きさを
/// 図面へ入れないための柵。範囲は境界ボックスで見る（円・円弧は半径を含む）。
/// 作図線と、作図線を含むインスタンスは範囲が無限なので、通過点（基点）と倍率で見る。
///
/// # Errors
///
/// 上限を超える場合。
pub fn check_extent(g: &Geometry, defs: &DefinitionTable) -> Result<(), String> {
    use crate::limits::MAX_COORDINATE;
    let within = |p: Point2| p.x.abs() <= MAX_COORDINATE && p.y.abs() <= MAX_COORDINATE;
    let ok = match g {
        Geometry::Xline(x) => within(x.origin),
        Geometry::Instance(i) if !g.is_bounded(defs) => {
            within(i.placement.origin) && i.placement.scale <= MAX_COORDINATE
        }
        _ => {
            let b = g.bbox(defs);
            b.is_empty() || (within(b.min) && within(b.max))
        }
    };
    if ok {
        Ok(())
    } else {
        Err(format!(
            "{} の座標・大きさが上限（絶対値 {MAX_COORDINATE:e}）を超えます",
            geometry_type(g)
        ))
    }
}

// ---- 図形（属性つき） ------------------------------------------------------

/// 色を JSON にする。レイヤに従うなら `"bylayer"`、個別指定なら ACI の番号。
#[must_use]
pub fn color_to_json(c: ColorSpec) -> Value {
    match c {
        ColorSpec::ByLayer => json!("bylayer"),
        ColorSpec::Aci(aci) => json!(aci.0),
    }
}

/// 図形 1 つの要約（一覧用）。形の中身は含めない。
#[must_use]
pub fn entity_summary_json(doc: &Document, tag: DrawingTag, id: EntityId, e: &Entity) -> Value {
    json!({
        "id": crate::ids::format_id(tag, id),
        "type": geometry_type(&e.geom),
        "layer": layer_name(doc, e),
        "bbox": aabb_to_json(e.bbox(doc.definitions())),
    })
}

/// 図形 1 つの全体（ID・属性・形）。
#[must_use]
pub fn entity_to_json(doc: &Document, tag: DrawingTag, id: EntityId, e: &Entity) -> Value {
    let mut out = Map::new();
    out.insert("id".into(), json!(crate::ids::format_id(tag, id)));
    out.insert("layer".into(), json!(layer_name(doc, e)));
    out.insert("color".into(), color_to_json(e.color));
    out.insert(
        "group".into(),
        json!(e
            .group
            .and_then(|g| doc.groups().get(g))
            .map(|g| g.name.as_str())),
    );
    out.insert("bbox".into(), aabb_to_json(e.bbox(doc.definitions())));
    out.insert(
        "geometry".into(),
        geometry_to_json(&e.geom, doc.definitions()),
    );
    Value::Object(out)
}

fn layer_name<'a>(doc: &'a Document, e: &Entity) -> Option<&'a str> {
    doc.layers().get(e.layer).map(|l| l.name.as_str())
}

// ---- レイヤ ----------------------------------------------------------------

/// 線種の名前（JSON）。DXF の名前の小文字。
pub const LINETYPES: [&str; 4] = ["continuous", "dashed", "center", "hidden"];

/// 線種を JSON の名前にする。
#[must_use]
pub fn linetype_name(t: LineType) -> &'static str {
    match t {
        LineType::Continuous => "continuous",
        LineType::Dashed => "dashed",
        LineType::Center => "center",
        LineType::Hidden => "hidden",
    }
}

/// 線種を名前から読む（大文字小文字は問わない）。[`linetype_name`] の逆。
///
/// # Errors
///
/// 知らない名前の場合。
pub fn linetype_from_json(v: &Value, what: &str) -> Result<LineType, String> {
    let name = v.as_str().ok_or_else(|| {
        format!(
            "{what} は文字列（{}）で指定してください",
            LINETYPES.join(" / ")
        )
    })?;
    LineType::all()
        .into_iter()
        .find(|t| linetype_name(*t).eq_ignore_ascii_case(name))
        .ok_or_else(|| format!("{what} {name} は扱えません（{}）", LINETYPES.join(" / ")))
}

/// レイヤの色（ACI 1〜255）を読む。0（BYBLOCK）と 256（BYLAYER）はレイヤの色にならないので拒む。
///
/// # Errors
///
/// 整数でない・範囲の外の場合。
pub fn aci_from_json(v: &Value, what: &str) -> Result<AciColor, String> {
    v.as_u64()
        .and_then(|n| u8::try_from(n).ok())
        .filter(|n| *n >= 1)
        .map(AciColor)
        .ok_or_else(|| format!("{what} は ACI の色番号 1〜255 の整数で指定してください（1 赤・2 黄・3 緑・4 水色・5 青・6 紫・7 白）"))
}

/// レイヤ 1 つを JSON にする。
#[must_use]
pub fn layer_to_json(layer: &Layer, current: bool, entity_count: usize) -> Value {
    json!({
        "name": layer.name,
        "color": layer.color.0,
        "visible": layer.visible,
        "locked": layer.locked,
        "linetype": linetype_name(layer.linetype),
        "current": current,
        "entity_count": entity_count,
    })
}

// ---- コンポーネント ----------------------------------------------------------

/// 束縛の対象（[`Slot`]）を、図形の JSON の項目名で表す（`start.x`・`radius`・`vertices[3].y` など）。
///
/// Rust の `Debug` の綴り（`PolylineVx(3)`）を JSON の約束にしない（PR #84 レビューの非ブロッキング 5）。
/// 名前は [`geometry_to_json`] の項目名に合わせてあるので、LLM は `get_entities` の出力と突き合わせられる。
/// 逆は [`slot_from_name`]。角度（`start_angle`・`angle`・`rotation`）は度。
#[must_use]
pub fn slot_name(slot: Slot) -> String {
    match slot {
        Slot::LineAx => "start.x".into(),
        Slot::LineAy => "start.y".into(),
        Slot::LineBx => "end.x".into(),
        Slot::LineBy => "end.y".into(),
        Slot::CircleCx | Slot::ArcCx => "center.x".into(),
        Slot::CircleCy | Slot::ArcCy => "center.y".into(),
        Slot::CircleR | Slot::ArcR => "radius".into(),
        Slot::ArcStart => "start_angle".into(),
        Slot::ArcEnd => "end_angle".into(),
        Slot::XlineOx | Slot::InstanceX => "origin.x".into(),
        Slot::XlineOy | Slot::InstanceY => "origin.y".into(),
        Slot::XlineAngle => "angle".into(),
        Slot::PolylineVx(i) => format!("vertices[{i}].x"),
        Slot::PolylineVy(i) => format!("vertices[{i}].y"),
        Slot::InstanceRotation => "rotation".into(),
        Slot::InstanceScale => "scale".into(),
        Slot::TextX => "position.x".into(),
        Slot::TextY => "position.y".into(),
        Slot::TextHeight => "height".into(),
        Slot::TextRotation => "rotation".into(),
    }
}

/// 図形の種類（[`ENTITY_TYPES`]）と項目名から [`Slot`] を求める。[`slot_name`] の逆。
///
/// 同じ項目名（`center.x`・`origin.x`）が種類によって別の [`Slot`] になるので、種類も受け取る。
#[must_use]
pub fn slot_from_name(geometry_type: &str, name: &str) -> Option<Slot> {
    let fixed = match (geometry_type, name) {
        ("line", "start.x") => Some(Slot::LineAx),
        ("line", "start.y") => Some(Slot::LineAy),
        ("line", "end.x") => Some(Slot::LineBx),
        ("line", "end.y") => Some(Slot::LineBy),
        ("circle", "center.x") => Some(Slot::CircleCx),
        ("circle", "center.y") => Some(Slot::CircleCy),
        ("circle", "radius") => Some(Slot::CircleR),
        ("arc", "center.x") => Some(Slot::ArcCx),
        ("arc", "center.y") => Some(Slot::ArcCy),
        ("arc", "radius") => Some(Slot::ArcR),
        ("arc", "start_angle") => Some(Slot::ArcStart),
        ("arc", "end_angle") => Some(Slot::ArcEnd),
        ("xline", "origin.x") => Some(Slot::XlineOx),
        ("xline", "origin.y") => Some(Slot::XlineOy),
        ("xline", "angle") => Some(Slot::XlineAngle),
        ("instance", "origin.x") => Some(Slot::InstanceX),
        ("instance", "origin.y") => Some(Slot::InstanceY),
        ("instance", "rotation") => Some(Slot::InstanceRotation),
        ("instance", "scale") => Some(Slot::InstanceScale),
        ("text", "position.x") => Some(Slot::TextX),
        ("text", "position.y") => Some(Slot::TextY),
        ("text", "height") => Some(Slot::TextHeight),
        ("text", "rotation") => Some(Slot::TextRotation),
        _ => None,
    };
    if fixed.is_some() || geometry_type != "polyline" {
        return fixed;
    }
    // vertices[<10 進>].x / .y
    let rest = name.strip_prefix("vertices[")?;
    let (index, axis) = rest.split_once("].")?;
    if index.is_empty() || !index.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let i: u32 = index.parse().ok()?;
    match axis {
        "x" => Some(Slot::PolylineVx(i)),
        "y" => Some(Slot::PolylineVy(i)),
        _ => None,
    }
}

/// パラメータの宣言を JSON にする。
#[must_use]
pub fn param_decl_to_json(p: &ParamDecl) -> Value {
    let (ty, choices) = match &p.ty {
        ParamType::Number => ("number", None),
        ParamType::Bool => ("bool", None),
        ParamType::Choice(c) => ("choice", Some(c.clone())),
    };
    json!({
        "name": p.name,
        "type": ty,
        "choices": choices,
        "default": p.default.to_string(),
        "range": p.range.map(|(lo, hi)| json!([lo, hi])),
    })
}

/// 束縛を JSON にする。`entity` は定義の中の図形の添字、`field` は [`slot_name`]。
#[must_use]
pub fn binding_to_json(b: &Binding, def: &Definition) -> Value {
    json!({
        "entity": b.entity,
        "entity_type": def.entities.get(b.entity).map(|e| geometry_type(&e.geom)),
        "field": slot_name(b.slot),
        "label": b.slot.label(),
        "expr": b.expr.to_string(),
    })
}

/// コンポーネント定義を JSON にする。
#[must_use]
pub fn component_to_json(def: &Definition, instance_count: usize) -> Value {
    json!({
        "name": def.name,
        "origin": point_to_json(def.origin),
        "entity_count": def.entities.len(),
        "instance_count": instance_count,
        "params": def.params.iter().map(param_decl_to_json).collect::<Vec<_>>(),
        "bindings": def.bindings.iter().map(|b| binding_to_json(b, def)).collect::<Vec<_>>(),
    })
}

/// 定義の中の図形の一覧（`list_components` の `contents`）。`index` は束縛の `entity` と同じ添字。
/// 形は定義座標（基点 `origin` が挿入点に来る）。
#[must_use]
pub fn definition_contents_json(def: &Definition, defs: &DefinitionTable) -> Value {
    Value::Array(
        def.entities
            .iter()
            .enumerate()
            .map(|(i, e)| {
                json!({
                    "index": i,
                    "geometry": geometry_to_json(&e.geom, defs),
                })
            })
            .collect(),
    )
}

/// 図形に束縛できる項目名（[`slot_name`] の綴り）の説明。`bind` の誤りの説明に使う。
#[must_use]
pub fn slot_fields_hint(g: &Geometry) -> String {
    match g {
        Geometry::Line(_) => "start.x, start.y, end.x, end.y".to_owned(),
        Geometry::Circle(_) => "center.x, center.y, radius".to_owned(),
        Geometry::Arc(_) => "center.x, center.y, radius, start_angle, end_angle".to_owned(),
        Geometry::Xline(_) => "origin.x, origin.y, angle".to_owned(),
        Geometry::Polyline(p) => format!(
            "vertices[i].x, vertices[i].y（i は 0〜{}。bulge は束縛できません）",
            p.vertices.len().saturating_sub(1)
        ),
        Geometry::Instance(_) => "origin.x, origin.y, rotation, scale".to_owned(),
        Geometry::Text(_) => "position.x, position.y, height, rotation".to_owned(),
        Geometry::Dimension(_) => "（寸法には束縛できる項目がありません）".to_owned(),
        Geometry::Hatch(_) => "（塗りには束縛できる項目がありません）".to_owned(),
    }
}

// ---- パラメータ（入力） -------------------------------------------------------

/// パラメータの型の名前（JSON の `type`）。[`param_decl_to_json`] と同じ綴り。
pub const PARAM_TYPES: [&str; 3] = ["number", "bool", "choice"];

/// 式の文字列を読む（長さの上限つき）。パラメータを参照してよい。参照先と型は呼び出し側で確かめる。
///
/// # Errors
///
/// 長すぎる・式として読めない場合。
pub fn expr_from_str(src: &str, what: &str) -> Result<cad_core::expr::Expr, String> {
    if src.len() > crate::limits::MAX_EXPR_BYTES {
        return Err(format!(
            "{what} の式が長すぎます（上限 {} バイト）",
            crate::limits::MAX_EXPR_BYTES
        ));
    }
    cad_core::expr::parse(src).map_err(|e| format!("{what} の式 {src:?} を読めません: {e}"))
}

/// パラメータ名として使えるか。**式の中でその名前のまま参照できること**。
///
/// アプリの `PARAM` は名前を確かめないが、式で読めない名前（空白・記号を含む、`真` や `sin` のような
/// 語、全角英数字 = 式の中では半角に直される）を宣言すると、どの束縛からも参照できない。
///
/// # Errors
///
/// 使えない名前の場合。
pub fn check_param_name(name: &str) -> Result<(), String> {
    use cad_core::expr::{parse, Expr};
    if name.chars().count() > crate::limits::MAX_NAME_CHARS {
        return Err(format!(
            "パラメータ名が長すぎます（上限 {} 文字）",
            crate::limits::MAX_NAME_CHARS
        ));
    }
    if parse(name).ok() == Some(Expr::Var(name.to_owned())) {
        return Ok(());
    }
    Err(format!(
        "パラメータ名 {name:?} は式の中で名前として読めません（英字・日本語・下線で始め、空白・記号・全角英数字を含めない。\
         真・偽・true・false・if・then・else や sin などの関数名は使えない）"
    ))
}

/// 選択肢の候補として使えるか。式の中の `'候補'` と同じ文字列として読めること。
fn check_choice_option(opt: &str, what: &str) -> Result<(), String> {
    use cad_core::expr::{parse, Expr};
    let literal = parse(&format!("'{opt}'")).ok();
    if opt.is_empty()
        || opt.trim() != opt
        || opt.chars().count() > crate::limits::MAX_NAME_CHARS
        || literal != Some(Expr::Literal(ParamValue::Choice(opt.to_owned())))
    {
        return Err(format!(
            "{what} の候補 {opt:?} は使えません（空・前後の空白・引用符・全角の記号や英数字を含まない、{} 文字までの文字列）",
            crate::limits::MAX_NAME_CHARS
        ));
    }
    Ok(())
}

/// パラメータの宣言を JSON から読む（`set_component_params`）。
///
/// `{name, type, default, min?, max?, options?}`。`type` は [`PARAM_TYPES`]。
/// [`param_decl_to_json`]（`list_components`）の出力もそのまま読めるよう、`options` の代わりの `choices`、
/// `min` / `max` の代わりの `range: [下限, 上限]` も受け付ける。`null` の項目は書かなかったのと同じ。
///
/// | 型 | `default` |
/// |---|---|
/// | `number` | 数値か式の文字列（他のパラメータを参照してよい）。必須 |
/// | `bool` | 真偽か式の文字列。必須 |
/// | `choice` | 候補の名前そのもの（`'候補'` のように引用符で囲んでもよい）か式の文字列。省くと最初の候補 |
///
/// ここでは形だけを読む。既定値の型・範囲・参照先・循環は、宣言の全体を見て道具の側で確かめる
/// （他のパラメータを参照する既定値があるため）。
///
/// # Errors
///
/// 形が違う・名前が使えない・候補が無い・範囲が逆などの場合。
pub fn param_decl_from_json(v: &Value, what: &str) -> Result<ParamDecl, String> {
    use cad_core::expr::Expr;
    let m = v.as_object().ok_or_else(|| {
        format!("{what} は {{name, type, default, …}} のオブジェクトで指定してください")
    })?;
    let allowed = [
        "name", "type", "default", "min", "max", "options", "choices", "range",
    ];
    if let Some(extra) = m.keys().find(|k| !allowed.contains(&k.as_str())) {
        return Err(format!(
            "{what} に不明な項目 {extra} があります（使えるのは {}）",
            allowed.join(", ")
        ));
    }
    let get = |k: &str| m.get(k).filter(|v| !v.is_null());
    let name = get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{what}.name を文字列で指定してください"))?;
    check_param_name(name).map_err(|e| format!("{what}: {e}"))?;
    let what = format!("{what}（{name}）");
    let ty = get("type").and_then(Value::as_str).ok_or_else(|| {
        format!(
            "{what}.type を {} のどれかで指定してください",
            PARAM_TYPES.join(" / ")
        )
    })?;

    // 候補（options か choices のどちらか一方）。
    let options = match (get("options"), get("choices")) {
        (Some(_), Some(_)) => {
            return Err(format!(
                "{what}: options と choices は同じものです。どちらか一方で指定してください"
            ))
        }
        (Some(o), None) | (None, Some(o)) => Some(o),
        (None, None) => None,
    };
    // 範囲（min と max か、range のどちらか）。
    let range = match (get("min"), get("max"), get("range")) {
        (None, None, None) => None,
        (Some(lo), Some(hi), None) => Some((
            number_from_json(lo, &format!("{what}.min"))?,
            number_from_json(hi, &format!("{what}.max"))?,
        )),
        (None, None, Some(r)) => match r.as_array().map(Vec::as_slice) {
            Some([lo, hi]) => Some((
                number_from_json(lo, &format!("{what}.range[0]"))?,
                number_from_json(hi, &format!("{what}.range[1]"))?,
            )),
            _ => return Err(format!("{what}.range は [下限, 上限] で指定してください")),
        },
        (_, _, Some(_)) => {
            return Err(format!(
                "{what}: range と min / max は同じものです。どちらか一方で指定してください"
            ))
        }
        _ => {
            return Err(format!(
                "{what}: 範囲は min と max を両方指定してください（片側だけの範囲は持てません）"
            ))
        }
    };
    if let Some((lo, hi)) = range {
        if lo > hi {
            return Err(format!(
                "{what}: 範囲の下限 {lo} が上限 {hi} より大きいです"
            ));
        }
    }

    let default_expr = |v: &Value| -> Result<Expr, String> {
        match v {
            Value::String(src) => expr_from_str(src, &format!("{what}.default")),
            Value::Number(_) => Ok(Expr::number(number_from_json(
                v,
                &format!("{what}.default"),
            )?)),
            Value::Bool(b) => Ok(Expr::Literal(ParamValue::Bool(*b))),
            _ => Err(format!(
                "{what}.default は数値・真偽・式の文字列で指定してください"
            )),
        }
    };

    let (ty, default) = match ty {
        "number" | "bool" => {
            if options.is_some() {
                return Err(format!(
                    "{what}: options（選択肢）は type が choice のときだけ使えます"
                ));
            }
            if ty == "bool" && range.is_some() {
                return Err(format!(
                    "{what}: 範囲（min / max）は type が number のときだけ使えます"
                ));
            }
            let d = get("default")
                .ok_or_else(|| format!("{what}.default（既定値）を指定してください"))?;
            let ty = if ty == "number" {
                ParamType::Number
            } else {
                ParamType::Bool
            };
            (ty, default_expr(d)?)
        }
        "choice" => {
            if range.is_some() {
                return Err(format!(
                    "{what}: 範囲（min / max）は type が number のときだけ使えます"
                ));
            }
            let list = options
                .and_then(Value::as_array)
                .ok_or_else(|| format!("{what}.options（候補の文字列の配列）を指定してください"))?;
            if list.is_empty() || list.len() > crate::limits::MAX_CHOICE_OPTIONS {
                return Err(format!(
                    "{what}.options は 1 個以上 {} 個以下で指定してください",
                    crate::limits::MAX_CHOICE_OPTIONS
                ));
            }
            let mut opts: Vec<String> = Vec::with_capacity(list.len());
            for o in list {
                let o = o
                    .as_str()
                    .ok_or_else(|| format!("{what}.options の要素は文字列で指定してください"))?;
                check_choice_option(o, &what)?;
                if opts.iter().any(|x| x == o) {
                    return Err(format!("{what}.options に {o:?} が重複しています"));
                }
                opts.push(o.to_owned());
            }
            let default = match get("default") {
                None => Expr::Literal(ParamValue::Choice(opts[0].clone())),
                Some(Value::String(s)) => {
                    // 候補の名前そのもの、または list_components が出す '候補' の形。
                    let unquoted = s
                        .strip_prefix('\'')
                        .and_then(|t| t.strip_suffix('\''))
                        .or_else(|| s.strip_prefix('"').and_then(|t| t.strip_suffix('"')))
                        .unwrap_or(s);
                    if opts.iter().any(|o| o == unquoted) {
                        Expr::Literal(ParamValue::Choice(unquoted.to_owned()))
                    } else {
                        expr_from_str(s, &format!("{what}.default"))?
                    }
                }
                Some(other) => default_expr(other)?,
            };
            (ParamType::Choice(opts), default)
        }
        other => {
            return Err(format!(
                "{what}.type {other} は扱えません（{}）",
                PARAM_TYPES.join(" / ")
            ))
        }
    };
    Ok(ParamDecl {
        name: name.to_owned(),
        ty,
        default,
        range,
    })
}

/// 宣言の型と範囲の説明（「数値（範囲 0〜100）」「選択（引違い / 開き）」など）。
#[must_use]
pub fn describe_param_type(decl: &ParamDecl) -> String {
    match (&decl.ty, decl.range) {
        (ParamType::Number, Some((lo, hi))) => format!("数値（範囲 {lo}〜{hi}）"),
        (ParamType::Number, None) => "数値".to_owned(),
        (ParamType::Bool, _) => "真偽".to_owned(),
        (ParamType::Choice(opts), _) => format!("選択（{}）", opts.join(" / ")),
    }
}

/// インスタンスのパラメータの値を JSON から読む（`insert_component` の `params`・`set_instance_params`）。
///
/// **宣言の型で読み方を決める。** 数値は JSON の数値か式の文字列（パラメータは使えない）、
/// 真偽は `true` / `false`、選択は候補の名前そのもの。型と範囲に合わなければ拒む
/// （`SetInstanceOverride` も拒むが、何が違うかをここで説明する）。
///
/// # Errors
///
/// 型・範囲に合わない場合。
pub fn param_value_from_json(
    decl: &ParamDecl,
    v: &Value,
    what: &str,
) -> Result<ParamValue, String> {
    let value = match (&decl.ty, v) {
        (ParamType::Number, Value::Number(_) | Value::String(_)) => {
            ParamValue::Number(number_from_json(v, what)?)
        }
        (ParamType::Bool, Value::Bool(b)) => ParamValue::Bool(*b),
        (ParamType::Choice(_), Value::String(s)) => ParamValue::Choice(s.clone()),
        _ => {
            return Err(format!(
                "{what} はパラメータ {} の型 {} の値で指定してください（受け取った値: {v}）",
                decl.name,
                describe_param_type(decl)
            ))
        }
    };
    if decl.accepts(&value) {
        Ok(value)
    } else {
        Err(format!(
            "{what} の値 {value} はパラメータ {} の {} に合いません",
            decl.name,
            describe_param_type(decl)
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_core::geom::tolerance::{eq_angle, eq_len};
    use std::f64::consts::FRAC_PI_2;

    fn defs() -> DefinitionTable {
        DefinitionTable::new()
    }

    #[test]
    fn degrees_and_radians_are_inverse() {
        assert!(eq_angle(deg_to_rad(90.0), FRAC_PI_2));
        assert!(eq_len(rad_to_deg(FRAC_PI_2), 90.0));
    }

    #[test]
    fn point_accepts_object_and_array() {
        let a = point_from_json(&json!({"x": 1.5, "y": -2}), "p").unwrap();
        let b = point_from_json(&json!([1.5, -2]), "p").unwrap();
        assert_eq!(a, b);
        assert_eq!(a, Point2::new(1.5, -2.0));
    }

    #[test]
    fn point_rejects_wrong_shapes() {
        for bad in [
            json!({"x": 1}),
            json!({"x": 1, "y": 2, "z": 3}),
            json!([1, 2, 3]),
            json!("1,2"),
            json!({"x": "1+", "y": 2}),
            json!({"x": true, "y": 2}),
        ] {
            assert!(point_from_json(&bad, "p").is_err(), "{bad} を拒むこと");
        }
    }

    #[test]
    fn empty_and_unbounded_boxes_are_null() {
        assert_eq!(aabb_to_json(Aabb::EMPTY), Value::Null);
        assert_eq!(aabb_to_json(Aabb::UNBOUNDED), Value::Null);
        let b = Aabb::new(Point2::new(2.0, 3.0), Point2::new(0.0, 1.0));
        assert_eq!(
            aabb_to_json(b),
            json!({"min": {"x": 0.0, "y": 1.0}, "max": {"x": 2.0, "y": 3.0}})
        );
    }

    #[test]
    fn aabb_from_json_normalizes_corners() {
        let b = aabb_from_json(&json!({"min": [5, 5], "max": [0, 0]}), "bbox").unwrap();
        assert_eq!(b.min, Point2::new(0.0, 0.0));
        assert_eq!(b.max, Point2::new(5.0, 5.0));
        assert!(aabb_from_json(&json!({"min": [0, 0]}), "bbox").is_err());
    }

    /// 角度は出力も入力も度。90 度の円弧が π/2 ラジアンとして入ること
    /// （変換の掛け忘れ・掛けすぎを小さくない角度で捕まえる）。
    #[test]
    fn arc_angles_are_degrees_in_json() {
        let g = geometry_from_json(
            &json!({"type": "arc", "center": [0, 0], "radius": 2, "start_angle": 90, "end_angle": 180}),
            &defs(),
        )
        .unwrap();
        let Geometry::Arc(a) = &g else {
            panic!("円弧のはず")
        };
        assert!(eq_angle(a.start_angle, FRAC_PI_2));
        let out = geometry_to_json(&g, &defs());
        assert!(eq_len(out["start_angle"].as_f64().unwrap(), 90.0));
        assert!(eq_len(out["end_angle"].as_f64().unwrap(), 180.0));
    }

    /// 出力した JSON を読み戻すと同じ形になること（インスタンス以外の全種類）。
    #[test]
    fn geometry_json_round_trips() {
        let shapes = [
            Geometry::Line(Line::new(Point2::new(0.0, 0.0), Point2::new(3.0, 4.0))),
            Geometry::Circle(Circle::new(Point2::new(1.0, 1.0), 2.5)),
            Geometry::Arc(Arc::new(Point2::new(0.0, 0.0), 1.0, 0.25, 2.0)),
            Geometry::Xline(Xline::at_angle(Point2::new(1.0, 2.0), 0.5)),
            Geometry::Polyline(Polyline::new(
                vec![
                    Point2::new(0.0, 0.0),
                    Point2::new(1.0, 0.0),
                    Point2::new(1.0, 1.0),
                ],
                true,
            )),
            Geometry::Polyline(Polyline::with_bulges(
                vec![
                    PolyVertex::new(Point2::new(0.0, 0.0), 1.0 / 3.0),
                    PolyVertex::new(Point2::new(1.0, 0.0), 0.0),
                    PolyVertex::new(Point2::new(1.0, 1.0), -2.5),
                ],
                true,
            )),
        ];
        for g in shapes {
            let back = geometry_from_json(&geometry_to_json(&g, &defs()), &defs())
                .unwrap_or_else(|e| panic!("{g:?} を読み戻せない: {e}"));
            match (&g, &back) {
                (Geometry::Arc(a), Geometry::Arc(b)) => {
                    assert!(eq_angle(a.start_angle, b.start_angle));
                    assert!(eq_angle(a.end_angle, b.end_angle));
                    assert!(eq_len(a.radius, b.radius));
                }
                (Geometry::Xline(a), Geometry::Xline(b)) => {
                    assert!(a.origin.eq_tol(b.origin));
                    assert!(a.direction.eq_tol(b.direction));
                }
                _ => assert_eq!(g, back),
            }
        }
    }

    #[test]
    fn degenerate_and_non_finite_shapes_are_rejected() {
        let d = defs();
        // 長さ 0 の線分・半径 0 の円・頂点が足りないポリライン。
        for bad in [
            json!({"type": "line", "start": [1, 1], "end": [1, 1]}),
            json!({"type": "circle", "center": [0, 0], "radius": 0}),
            json!({"type": "circle", "center": [0, 0], "radius": -1}),
            json!({"type": "polyline", "vertices": [[0, 0]]}),
            json!({"type": "polyline", "vertices": [[0, 0, 1, 2], [1, 1]]}),
            json!({"type": "polyline", "vertices": [[0, 0, null], [1, 1]]}),
            json!({"type": "polyline", "vertices": [[0, 0, 1]], "closed": true}),
            json!({"type": "line", "start": [0, 0, 1], "end": [1, 1]}),
            json!({"type": "line", "start": {"x": 0, "y": 0, "bulge": 1}, "end": [1, 1]}),
            json!({"type": "xline", "origin": [0, 0], "direction": [0, 0]}),
            json!({"type": "xline", "origin": [0, 0]}),
            json!({"type": "xline", "origin": [0, 0], "angle": 45, "direction": [1, 0]}),
            json!({"type": "spline", "points": []}),
            json!({"type": "line", "start": [0, 0], "end": [1, 1], "color": 1}),
        ] {
            assert!(geometry_from_json(&bad, &d).is_err(), "{bad} を拒むこと");
        }
        assert!(number_from_json(&json!(f64::MAX), "v").is_ok());
        assert!(number_from_json(&json!(null), "v").is_err());
    }

    /// 直線だけのポリラインの出力は、ただの点の列のまま（`bulge` の項目は増えない）。
    #[test]
    fn straight_polylines_have_no_bulges_in_json() {
        let g = Geometry::Polyline(Polyline::rectangle(Point2::ORIGIN, Point2::new(2.0, 1.0)));
        assert_eq!(
            geometry_to_json(&g, &defs()),
            json!({
                "type": "polyline",
                "vertices": [
                    {"x": 0.0, "y": 0.0}, {"x": 2.0, "y": 0.0},
                    {"x": 2.0, "y": 1.0}, {"x": 0.0, "y": 1.0},
                ],
                "closed": true,
            })
        );
    }

    /// JSON の数値は最後のビットまで正確に読む（serde_json の float_roundtrip）。既定の読み取りは
    /// 1 ULP ずれることがあり、get_entities の出力を modify_entities へ渡し返すと形が黙ってずれた。
    #[test]
    fn json_numbers_round_trip_exactly() {
        for x in [
            0.969_015_731_406_869_6_f64,
            1.0 / 3.0,
            std::f64::consts::PI * 1e5,
            123.456_789_012_345_67,
        ] {
            let text = json!(x).to_string();
            let back: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(back.as_f64().unwrap().to_bits(), x.to_bits(), "{text}");
        }
    }

    /// 数値の代わりに式の文字列を書ける。式の中の角度は度。
    #[test]
    fn numbers_accept_expressions() {
        let n = |v: Value| number_from_json(&v, "v");
        assert!(eq_len(n(json!("100*2+5")).unwrap(), 205.0));
        assert!(eq_len(n(json!("sqrt(2)*sqrt(2)")).unwrap(), 2.0));
        assert!(eq_len(n(json!("cos(60)")).unwrap(), 0.5), "角度は度");
        let p = point_from_json(&json!({"x": "10/4", "y": "-3"}), "p").unwrap();
        assert_eq!(p, Point2::new(2.5, -3.0));

        for (bad, needle) in [
            (json!("1/0"), "計算できません"),
            (json!("sqrt(-1)"), "計算できません"),
            (json!("幅 * 2"), "パラメータ"),
            (json!("1 +"), "読めません"),
            (json!(""), "読めません"),
            (json!("1 < 2"), "数値ではありません"),
            (
                json!("x".repeat(crate::limits::MAX_EXPR_BYTES + 1)),
                "長すぎ",
            ),
        ] {
            let e = n(bad.clone()).unwrap_err();
            assert!(e.contains(needle), "{bad}: {e}");
        }
        // 式で作った図形も validate を通る（半径 0 は拒む）。
        let g = geometry_from_json(
            &json!({"type": "circle", "center": ["1+1", 0], "radius": "5*2"}),
            &defs(),
        )
        .unwrap();
        assert_eq!(
            g,
            Geometry::Circle(Circle::new(Point2::new(2.0, 0.0), 10.0))
        );
        assert!(geometry_from_json(
            &json!({"type": "circle", "center": [0, 0], "radius": "5-5"}),
            &defs()
        )
        .is_err());
    }

    /// 円弧は 3 点でも、作図線は 2 点でも書ける。
    #[test]
    fn arcs_by_three_points_and_xlines_through_two() {
        let d = defs();
        let g = geometry_from_json(
            &json!({"type": "arc", "start": [10, 0], "through": [0, 10], "end": [-10, 0]}),
            &d,
        )
        .unwrap();
        let Geometry::Arc(a) = g else {
            panic!("円弧のはず")
        };
        assert!(a.center.eq_tol(Point2::new(0.0, 0.0)));
        assert!(eq_len(a.radius, 10.0));
        assert!(eq_angle(a.start_angle, 0.0) && eq_angle(a.end_angle, std::f64::consts::PI));

        // 通る点が下側なら、反時計回りに 180°→360°。
        let Geometry::Arc(b) = geometry_from_json(
            &json!({"type": "arc", "start": [10, 0], "through": [0, -10], "end": [-10, 0]}),
            &d,
        )
        .unwrap() else {
            panic!("円弧のはず")
        };
        assert!(b.contains_angle(-std::f64::consts::FRAC_PI_2));
        assert!(!b.contains_angle(std::f64::consts::FRAC_PI_2));

        for bad in [
            json!({"type": "arc", "start": [0, 0], "through": [1, 1], "end": [2, 2]}),
            json!({"type": "arc", "start": [0, 0], "through": [1, 1]}),
            json!({"type": "arc", "start": [0, 0], "through": [1, 1], "end": [2, 0], "radius": 1}),
            json!({"type": "xline", "origin": [1, 1], "through": [1, 1]}),
            json!({"type": "xline", "origin": [0, 0], "through": [1, 1], "angle": 45}),
        ] {
            assert!(geometry_from_json(&bad, &d).is_err(), "{bad} を拒むこと");
        }

        let Geometry::Xline(x) = geometry_from_json(
            &json!({"type": "xline", "origin": [0, 0], "through": [0, 5]}),
            &d,
        )
        .unwrap() else {
            panic!("作図線のはず")
        };
        assert!(eq_angle(x.angle(), std::f64::consts::FRAC_PI_2));
    }

    /// 文字は、変えたい項目だけを変えられる。読んだ JSON をそのまま渡し返しても変わらない。
    /// 新しく作ることは、まだできない。
    #[test]
    fn texts_can_be_changed_but_not_created() {
        let d = defs();
        let text = Text {
            rotation: 0.3,
            align: TextAlign::new(HAlign::Right, VAlign::Top),
            wrap_width: Some(12.5),
            ..Text::new(Point2::new(1.0, 2.0), 2.5, "注記\n2 行目")
        };
        let now = Geometry::Text(text.clone());
        let json = geometry_to_json(&now, &d);
        assert_eq!(json["type"], "text");
        assert_eq!(json["content"], "注記\n2 行目");
        assert_eq!(json["h_align"], "right");
        let same = apply_fields(&now, json.as_object().unwrap(), &d).unwrap();
        assert_eq!(same, now);
        assert!(geometry_from_json(&json, &d).is_err());

        let set = json!({"content": "図", "rotation": 90, "v_align": "middle", "wrap_width": null});
        let changed = apply_fields(&now, set.as_object().unwrap(), &d).unwrap();
        let expected = Text {
            rotation: FRAC_PI_2,
            align: TextAlign::new(HAlign::Right, VAlign::Middle),
            wrap_width: None,
            content: "図".to_owned(),
            ..text
        };
        assert_eq!(changed, Geometry::Text(expected));

        for bad in [
            json!({"height": 0}),
            json!({"content": " "}),
            json!({"content": 5}),
            json!({"h_align": "上"}),
        ] {
            let bad = bad.as_object().unwrap();
            assert!(apply_fields(&now, bad, &d).is_err(), "{bad:?} を拒むこと");
        }
    }

    /// 塗りは、輪・面積・周の長さ・模様を読める。値は変えられず、JSON から作れもしない。
    #[test]
    fn hatches_can_be_read_but_not_changed() {
        let d = DefinitionTable::new();
        let ring = |a: f64, b: f64| Polyline::rectangle(Point2::new(a, a), Point2::new(b, b));
        let loops = vec![ring(0.0, 10.0), ring(2.0, 4.0)];
        let lines = cad_core::geom::HatchLine::parallel(Point2::ORIGIN, 30.0_f64.to_radians(), 3.0);
        let solid = Hatch::new(loops.clone(), HatchFill::Solid).unwrap();
        let pattern = Hatch::new(loops, HatchFill::Lines(vec![lines])).unwrap();
        for (hatch, fill) in [(solid, "solid"), (pattern, "pattern")] {
            let now = Geometry::Hatch(hatch);
            let json = geometry_to_json(&now, &d);
            assert_eq!(json["type"], json!("hatch"));
            assert_eq!(json["fill"], json!(fill));
            assert_eq!(json["loops"][1][2], json!({"x": 4.0, "y": 4.0}));
            let is_pattern = fill == "pattern";
            assert_eq!(json.get("pattern_angle").is_some(), is_pattern);
            for (key, want) in [
                ("area", Some(96.0)),
                ("perimeter", Some(48.0)),
                ("pattern_angle", is_pattern.then_some(30.0)),
                ("pattern_spacing", is_pattern.then_some(3.0)),
            ] {
                let got = json.get(key).and_then(Value::as_f64);
                let is_same = match (got, want) {
                    (Some(got), Some(want)) => eq_len(got, want),
                    (got, want) => got == want,
                };
                assert!(is_same, "{key}: {got:?}");
            }
            let set = json!({"area": 5});
            let refused = apply_fields(&now, set.as_object().unwrap(), &d);
            assert_eq!(refused, Err(HATCH_IS_READ_ONLY.to_owned()));
            assert!(geometry_from_json(&json, &d).is_err());
        }
    }

    /// 寸法は、値と測る点と、画面に出ている字が読める。変えることと作ることは断る（理由つき）。
    #[test]
    fn dimensions_can_be_read_but_not_changed() {
        let d = defs();
        let shape = DimShape::Linear {
            a: Point2::new(0.0, 0.0),
            b: Point2::new(30.0, 40.0),
            angle: None,
            line_at: Point2::new(-8.0, 6.0),
        };
        let mut dim = Dimension::new(shape, cad_core::DimStyle::default());
        dim.text = Some("4-<>".to_owned());
        dim.style.scale = 10.0;
        dim.style.measure_factor = 2.0;
        let now = Geometry::Dimension(Box::new(dim));
        let json = geometry_to_json(&now, &d);
        for (key, want) in [
            ("type", json!("dimension")),
            ("measures", json!("length")),
            ("value", json!(100.0)),
            ("label", json!("4-100")),
            ("template", json!("4-<>")),
            ("text_height", json!(25.0)),
            ("text_place", json!("above")),
            ("end", json!({"x": 30.0, "y": 40.0})),
        ] {
            assert_eq!(json[key], want, "{key}");
        }
        let set = json!({"template": "5"});
        let refused = apply_fields(&now, set.as_object().unwrap(), &d);
        assert_eq!(refused, Err(DIMENSION_IS_READ_ONLY.to_owned()));
        assert!(geometry_from_json(&json, &d).is_err());

        let vertex = Point2::ORIGIN;
        let shape = DimShape::Angular {
            vertex,
            a: Point2::new(5.0, 0.0),
            b: Point2::new(0.0, 5.0),
            arc_at: Point2::new(-3.0, -3.0),
        };
        let dim = Dimension::new(shape, cad_core::DimStyle::default());
        let json = geometry_to_json(&Geometry::Dimension(Box::new(dim)), &d);
        assert!((json["value"].as_f64().unwrap() - 270.0).abs() < 0.001);
        assert_eq!(json["label"], "270°");
    }

    /// 上限の長さの中身は受け取れて、結果の上限の中で読み返せる。それより長い中身は、いまのままなら
    /// 渡し返せる。
    #[test]
    fn text_contents_are_bounded() {
        use crate::limits::{MAX_RESULT_BYTES, MAX_TEXT_CHARS};
        let d = defs();
        let set = |content: &str| json!({ "content": content }).as_object().unwrap().clone();
        let now = Geometry::Text(Text::new(Point2::ORIGIN, 1.0, "注記"));
        // JSON でいちばん長くなる字（4 バイト）。
        let longest = "𠮷".repeat(MAX_TEXT_CHARS);
        let changed = apply_fields(&now, &set(&longest), &d).unwrap();
        let bytes = geometry_to_json(&changed, &d).to_string().len();
        assert!(bytes < MAX_RESULT_BYTES / 2, "{bytes}");

        let long = "x".repeat(MAX_TEXT_CHARS + 1);
        let refused = apply_fields(&now, &set(&long), &d).unwrap_err();
        assert!(refused.contains("長すぎます"), "{refused}");
        let opened = Geometry::Text(Text::new(Point2::ORIGIN, 1.0, long.clone()));
        assert_eq!(apply_fields(&opened, &set(&long), &d).unwrap(), opened);
    }

    /// 大きすぎる座標は有限でも拒む。作図線は通過点で見る。
    #[test]
    fn extent_is_bounded() {
        use crate::limits::MAX_COORDINATE;
        let d = defs();
        let ok = Geometry::Line(Line::new(
            Point2::new(-MAX_COORDINATE, 0.0),
            Point2::new(MAX_COORDINATE, 0.0),
        ));
        assert!(check_extent(&ok, &d).is_ok());
        for bad in [
            Geometry::Line(Line::new(
                Point2::new(0.0, 0.0),
                Point2::new(MAX_COORDINATE * 2.0, 0.0),
            )),
            Geometry::Circle(Circle::new(Point2::new(0.0, 0.0), MAX_COORDINATE * 2.0)),
            Geometry::Xline(Xline::horizontal(Point2::new(0.0, -MAX_COORDINATE * 2.0))),
        ] {
            assert!(check_extent(&bad, &d).is_err(), "{bad:?}");
        }
    }

    /// 束縛の対象の名前は、図形の JSON の項目名と同じ綴りで、種類と組で読み戻せる。
    #[test]
    fn slot_names_round_trip() {
        let all = [
            ("line", Slot::LineAx),
            ("line", Slot::LineAy),
            ("line", Slot::LineBx),
            ("line", Slot::LineBy),
            ("circle", Slot::CircleCx),
            ("circle", Slot::CircleCy),
            ("circle", Slot::CircleR),
            ("arc", Slot::ArcCx),
            ("arc", Slot::ArcCy),
            ("arc", Slot::ArcR),
            ("arc", Slot::ArcStart),
            ("arc", Slot::ArcEnd),
            ("xline", Slot::XlineOx),
            ("xline", Slot::XlineOy),
            ("xline", Slot::XlineAngle),
            ("polyline", Slot::PolylineVx(0)),
            ("polyline", Slot::PolylineVy(12)),
            ("instance", Slot::InstanceX),
            ("instance", Slot::InstanceY),
            ("instance", Slot::InstanceRotation),
            ("instance", Slot::InstanceScale),
            ("text", Slot::TextX),
            ("text", Slot::TextY),
            ("text", Slot::TextHeight),
            ("text", Slot::TextRotation),
        ];
        for (ty, slot) in all {
            let name = slot_name(slot);
            assert_eq!(slot_from_name(ty, &name), Some(slot), "{ty} {name}");
            assert!(!name.contains('('), "Debug の綴りではない: {name}");
        }
        assert_eq!(slot_name(Slot::PolylineVy(12)), "vertices[12].y");
        for (ty, bad) in [
            ("line", "radius"),
            ("polyline", "vertices[].x"),
            ("polyline", "vertices[-1].x"),
            ("polyline", "vertices[1].z"),
            ("circle", "start.x"),
        ] {
            assert_eq!(slot_from_name(ty, bad), None, "{ty} {bad}");
        }
    }

    #[test]
    fn layer_attributes_are_read_strictly() {
        assert_eq!(
            linetype_from_json(&json!("DASHED"), "t").unwrap(),
            LineType::Dashed
        );
        for t in LineType::all() {
            assert_eq!(
                linetype_from_json(&json!(linetype_name(t)), "t").unwrap(),
                t
            );
        }
        assert!(linetype_from_json(&json!("dotted"), "t").is_err());
        assert_eq!(aci_from_json(&json!(255), "c").unwrap(), AciColor(255));
        for bad in [json!(0), json!(256), json!(-1), json!(1.5), json!("1")] {
            assert!(aci_from_json(&bad, "c").is_err(), "{bad}");
        }
    }

    #[test]
    fn instance_needs_an_existing_component() {
        let err = geometry_from_json(
            &json!({"type": "instance", "component": "無い", "origin": [0, 0]}),
            &defs(),
        )
        .unwrap_err();
        assert!(err.contains("無い"), "{err}");
    }
}
