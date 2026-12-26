//! 寸法を付ける道具: `add_dimension`。
//!
//! 項目の名前は、読み取り（`get_entities` の geometry）と同じ。読んだものをそのまま渡して置き直せる。

use cad_core::command::{AddEntities, SetDrawingSettings};
use cad_core::dimension::{DimShape, DimStyle, Dimension, TextPlace};
use cad_core::settings::DrawingSettings;
use cad_core::{Command, Entity, Geometry};
use serde_json::{json, Map, Value};

use super::draw::{join_problems, object_list};
use super::mutate::{
    apply, created_since, destination_layer, ensure_capacity, id_strings, max_slot,
};
use super::{Args, Tool, ToolResult};
use crate::convert::{
    check_extent, deg_to_rad, number_from_json, point_from_json, text_place_name,
};
use crate::limits::MAX_SHAPES_PER_CALL;
use crate::server::Server;

const MEASURES: [&str; 4] = ["length", "radius", "diameter", "angle"];

/// 受け取る項目。読み取りだけの `value`・`label`・`text_height` も、読んだものをそのまま渡せるように
/// 断らない（使わない）。
const KNOWN: [&str; 19] = [
    "type",
    "measures",
    "start",
    "end",
    "angle",
    "line_at",
    "center",
    "on",
    "vertex",
    "arc_at",
    "template",
    "text_at",
    "text_place",
    "scale",
    "measure_factor",
    "value",
    "label",
    "text_height",
    "id",
];

pub(super) const ADD_DIMENSION: Tool = Tool {
    name: "add_dimension",
    title: "寸法を付ける",
    description: "寸法をまとめて付ける（1 回の呼び出しが undo 1 回ぶん）。値は測る点から求まる。\
図形を動かしても付いてこないので、move_entities などで図形を動かすときは寸法の id も一緒に渡す。\
dimensions の各要素は measures と形（get_entities の geometry と同じ項目名）:\n\
- length: start, end（測る 2 点）, line_at（寸法線が通る点）, angle（測る向き。度。0 は水平、90 は垂直。省略か null は 2 点に平行）\n\
- radius・diameter: center, on（円周の上の点。矢印の先）\n\
- angle: vertex（頂点）, start, end（2 本の線の上の点）, arc_at（弧が通る点）。測るのは arc_at のある側の角\n\
どれも省略できる: template（文字のひな形。<> が測った値になる。例 \"4-<>\"、\"<>H7\"）, text_at（文字の位置。円の外に置くと引き出し線が付く）, \
text_place（above = 線の上、between = 線を切って間に、level = 線を切って間に水平に。省略時は図面の既定）, \
measure_factor（測った長さに掛ける倍率。省略時は図面の既定）。\n\
scale は大きさ（1:100 の図なら 100。紙の上で文字が 2.5mm になる）。図面に決まっていれば省略でき、決まっていなければ必要で、\
渡した値が図面の既定になる。寸法線どうしの間は 7 × scale が見やすい。\n\
layer（省略時は現在レイヤ）に置く。1 つでも成り立たなければ何も付けない。返り値の ids は dimensions と同じ順。",
    schema: || {
        (
            json!({
                "dimensions": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": MAX_SHAPES_PER_CALL,
                    "items": {
                        "type": "object",
                        "properties": { "measures": { "type": "string", "enum": MEASURES } },
                        "required": ["measures"],
                    },
                    "description": "付ける寸法の配列。例 {\"measures\": \"length\", \"start\": [0,0], \"end\": [3600,0], \"line_at\": [0,-700]}",
                },
                "scale": { "description": "大きさ（1:100 の図なら 100）。省略時は図面の既定" },
                "layer": { "type": "string", "description": "置くレイヤの名前（省略時は現在レイヤ）" },
            }),
            &["dimensions"],
        )
    },
    read_only: false,
    destructive: false,
    idempotent: false,
    run: add_dimension,
};

/// 書いてあって `null` でない項目。
fn given<'a>(item: &'a Map<String, Value>, key: &str) -> Option<&'a Value> {
    item.get(key).filter(|v| !v.is_null())
}

fn shape_from_json(item: &Map<String, Value>) -> Result<DimShape, String> {
    let point = |key: &str| {
        let v = given(item, key).ok_or_else(|| format!("{key} を指定してください"))?;
        point_from_json(v, key)
    };
    let measures = given(item, "measures").and_then(Value::as_str);
    Ok(match measures.unwrap_or_default() {
        "length" => DimShape::Linear {
            a: point("start")?,
            b: point("end")?,
            angle: given(item, "angle")
                .map(|v| number_from_json(v, "angle").map(deg_to_rad))
                .transpose()?,
            line_at: point("line_at")?,
        },
        "radius" => DimShape::Radius {
            center: point("center")?,
            on: point("on")?,
        },
        "diameter" => DimShape::Diameter {
            center: point("center")?,
            on: point("on")?,
        },
        "angle" => DimShape::Angular {
            vertex: point("vertex")?,
            a: point("start")?,
            b: point("end")?,
            arc_at: point("arc_at")?,
        },
        _ => {
            return Err(format!(
                "measures は {} のどれかで指定してください",
                MEASURES.join(" / ")
            ))
        }
    })
}

fn dimension_from_json(item: &Map<String, Value>, style: DimStyle) -> Result<Dimension, String> {
    if let Some(unknown) = item.keys().find(|k| !KNOWN.contains(&k.as_str())) {
        return Err(format!("知らない項目です: {unknown}"));
    }
    let number = |key, or: f64| given(item, key).map_or(Ok(or), |v| number_from_json(v, key));
    let text_place = match given(item, "text_place") {
        Some(v) => {
            let named = |place: &TextPlace| v.as_str() == Some(text_place_name(*place));
            let known = TextPlace::ALL.map(text_place_name).join(" / ");
            let place = TextPlace::ALL.into_iter().find(named);
            place.ok_or_else(|| format!("text_place は {known} のどれかで指定してください"))?
        }
        None => style.text_place,
    };
    let style = DimStyle {
        text_place,
        scale: number("scale", style.scale)?,
        measure_factor: number("measure_factor", style.measure_factor)?,
        ..style
    };
    let text = match given(item, "template") {
        Some(v) => {
            let text = v.as_str().ok_or("template は文字列で指定してください")?;
            Some(text.to_owned()).filter(|t| t != "<>")
        }
        None => None,
    };
    let text_at = given(item, "text_at")
        .map(|v| point_from_json(v, "text_at"))
        .transpose()?;
    Ok(Dimension {
        text,
        text_at,
        ..Dimension::new(shape_from_json(item)?, style)
    })
}

fn add_dimension(s: &mut Server, a: &Args) -> ToolResult {
    let items = object_list(a, "dimensions", MAX_SHAPES_PER_CALL)?;
    let layer = destination_layer(s, a.opt_str("layer")?)?;
    let decided = s.doc.settings().dim_style;
    let scale = a.value("scale").filter(|v| !v.is_null());
    let scale = scale.map(|v| number_from_json(v, "scale")).transpose()?;
    let mut style = decided.unwrap_or_default();
    match scale {
        Some(scale) => style.scale = scale,
        // 決めずに置くと、紙の上の大きさ（2.5mm）のまま図面に入り、建物の図では読めない。
        None if decided.is_none() && items.iter().any(|i| given(i, "scale").is_none()) => {
            return Err(
                "この図面は寸法の大きさがまだ決まっていません。scale を指定してください（1:100 の図なら 100）"
                    .to_owned(),
            )
        }
        None => {}
    }
    style.validate().map_err(|e| e.to_string())?;

    let mut entities = Vec::with_capacity(items.len());
    let mut problems = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let built = dimension_from_json(item, style).and_then(|d| {
            let geom = Geometry::Dimension(Box::new(d));
            geom.validate().map_err(|e| e.to_string())?;
            check_extent(&geom, s.doc.definitions())?;
            Ok(geom)
        });
        match built {
            Ok(g) => entities.push(Entity::new(g, layer)),
            Err(e) => problems.push(format!("dimensions[{i}]: {e}")),
        }
    }
    join_problems(
        problems,
        "1 つでも成り立たない寸法があるので、何も付けていません。",
    )?;
    ensure_capacity(&s.doc, entities.len())?;

    let before = max_slot(&s.doc);
    let mut commands: Vec<Box<dyn Command>> = Vec::new();
    if decided.is_none() && scale.is_some() {
        let settings = DrawingSettings {
            dim_style: Some(style),
        };
        commands.push(Box::new(SetDrawingSettings::new("DIM", settings)));
    }
    commands.push(Box::new(AddEntities::many("DIM", entities)));
    apply(s, "DIM", commands)?;
    let created = created_since(&s.doc, before);
    let label = |id| match s.doc.entities().get(id).map(|e| &e.geom) {
        Some(Geometry::Dimension(d)) => Some(d.label()),
        _ => None,
    };
    Ok(json!({
        "drawing": s.tag().name(),
        "ids": id_strings(s, &created),
        "labels": created.iter().map(|id| label(*id)).collect::<Vec<_>>(),
        "count": created.len(),
        "layer": s.doc.layers().get(layer).map(|l| l.name.as_str()),
    }))
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{mutate, ok, rejected, server};
    use super::*;
    use crate::test_util::TempDir;

    fn all_kinds() -> Value {
        json!([
            { "measures": "length", "start": [0, 0], "end": [3600, 0], "line_at": [0, -700] },
            { "measures": "length", "start": [0, 0], "end": [300, 400], "line_at": [0, 900],
              "angle": 0, "template": "4-<>" },
            { "measures": "radius", "center": [0, 0], "on": [50, 0], "text_at": [90, 30] },
            { "measures": "diameter", "center": [0, 0], "on": ["25*2", 0], "text_place": "between" },
            { "measures": "angle", "vertex": [0, 0], "start": [100, 0], "end": [0, 100],
              "arc_at": [80, 80], "text_place": "level" },
        ])
    }

    #[test]
    fn every_kind_is_added_in_one_step_and_reads_back() {
        let dir = TempDir::new("dimension");
        let mut s = server(&dir);
        let made = mutate(
            &mut s,
            "add_dimension",
            json!({ "dimensions": all_kinds(), "scale": 100 }),
        );
        assert_eq!(
            made["labels"],
            json!(["3600", "4-300", "R50", "φ100", "90°"])
        );
        assert_eq!(s.doc.settings().dim_style.map(|d| d.scale), Some(100.0));

        // 読んだものをそのまま渡すと、同じ寸法になる。
        let read = ok(&mut s, "get_entities", json!({ "ids": made["ids"] }));
        let read = read["entities"].as_array().expect("配列").iter();
        let again: Vec<Value> = read.map(|e| e["geometry"].clone()).collect();
        let copied = ok(&mut s, "add_dimension", json!({ "dimensions": again }));
        let shapes: Vec<_> = s.doc.entities().iter().map(|(_, e)| &e.geom).collect();
        assert_eq!(shapes[..5], shapes[5..]);
        assert_eq!(copied["count"], 5);

        s.doc.undo().expect("戻せる");
        s.doc.undo().expect("戻せる");
        assert_eq!(s.doc.entities().len(), 0);
        assert_eq!(s.doc.settings().dim_style, None, "大きさも 1 回で戻る");
    }

    #[test]
    fn bad_dimensions_are_refused_without_adding_anything() {
        let dir = TempDir::new("dimension");
        let mut s = server(&dir);
        let good =
            json!({ "measures": "length", "start": [0, 0], "end": [9, 0], "line_at": [0, 5] });
        let why = rejected(&mut s, "add_dimension", json!({ "dimensions": [good] }));
        assert!(why.contains("scale"), "{why}");
        for bad in [
            json!({}),
            json!({ "measures": "area" }),
            json!({ "measures": "length", "start": [0, 0], "end": [9, 0] }),
            json!({ "measures": "length", "start": [0, 0], "end": [0, 0], "line_at": [0, 5] }),
            json!({ "measures": "radius", "center": [0, 0], "on": [0, 0] }),
            json!({ "measures": "radius", "center": [0, 0], "on": [5, 0], "template": 3 }),
            json!({ "measures": "radius", "center": [0, 0], "on": [5, 0], "colour": "red" }),
            json!({ "measures": "radius", "center": [0, 0], "on": [5, 0], "scale": 0 }),
            json!({ "measures": "radius", "center": [0, 0], "on": [5, 0], "text_place": "below" }),
        ] {
            let args = json!({ "dimensions": [good, bad], "scale": 1 });
            let why = rejected(&mut s, "add_dimension", args);
            assert!(why.contains("dimensions[1]"), "{why}");
        }
        for scale in [json!(0), json!(-1), json!("nan")] {
            let args = json!({ "dimensions": [good], "scale": scale });
            rejected(&mut s, "add_dimension", args);
        }
        assert_eq!(s.doc.entities().len(), 0);
        assert_eq!(s.doc.settings().dim_style, None);
    }
}
