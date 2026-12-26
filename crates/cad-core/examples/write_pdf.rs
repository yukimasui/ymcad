//! 検証用の PDF を書き出す。`tools/validate_pdf.py` に食わせて、紙の上の大きさを画像で測る。
//! 拡張子が `.svg` なら、同じ図を SVG で書く（`tools/validate_svg.py`）。
//!
//! ```sh
//! cargo run -p cad-core --example write_pdf -- ruler.pdf 50
//! python3 tools/validate_pdf.py ruler.pdf --paper 420x297 --ruler
//! cargo run -p cad-core --example write_pdf -- ruler.svg 50
//! python3 tools/validate_svg.py ruler.svg --paper 420x297 --ruler
//! ```
//!
//! 図は、紙の上で 100mm の正方形と、その真ん中の半径 40mm の円（A3 横の真ん中）。円の中に、穴のある塗りつぶし・
//! 間隔 5mm の模様・線にすると潰れる模様（間隔 0.1mm）を 1 つずつ置く。数字は尺度の分母で、
//! 図面のほうをその倍率で大きく描く（どの尺度でも、紙の上では同じ図になる）。

use std::process::ExitCode;

use cad_core::command::AddEntities;
use cad_core::geom::{Circle, Hatch, HatchFill, HatchLine, Point2, Polyline};
use cad_core::pdf::{self, Ink, Paper, Pen, Placed, Ratio, Sheet, SvgSize, Zoom};
use cad_core::{Document, Entity, Geometry, LayerId};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(path), Ok(scale)) = (
        args.first(),
        args.get(1).map_or(Ok(1.0), |s| s.parse::<f64>()),
    ) else {
        eprintln!("使い方: write_pdf <出力パス> [尺度の分母]");
        return ExitCode::FAILURE;
    };
    let bytes = ruler(scale).map(|sheet| {
        if path.ends_with(".svg") {
            pdf::write_svg(&sheet, "定規", SvgSize::Paper, true).into_bytes()
        } else {
            pdf::write(&sheet, "定規")
        }
    });
    let result =
        bytes.and_then(|bytes| std::fs::write(path, bytes).map_err(|e| format!("書けません: {e}")));
    if let Err(why) = result {
        eprintln!("{why}");
        return ExitCode::FAILURE;
    }
    println!("書き出しました: {path}");
    ExitCode::SUCCESS
}

fn ruler(scale: f64) -> Result<Sheet, String> {
    let at = |x: f64, y: f64| Point2::new(x * scale, y * scale);
    let square = |x: f64, y: f64, side: f64| Polyline::rectangle(at(x, y), at(x + side, y + side));
    let stripes = |base: f64, spacing: f64| {
        let lines = HatchLine::parallel(at(0.0, base), 0.0, spacing * scale);
        HatchFill::Lines(vec![lines])
    };
    let hatch = |loops, fill| Hatch::new(loops, fill).map(Geometry::Hatch);
    let hatches = [
        hatch(
            vec![square(30.0, 40.0, 20.0), square(35.0, 45.0, 10.0)],
            HatchFill::Solid,
        ),
        hatch(vec![square(55.0, 40.0, 20.0)], stripes(42.5, 5.0)),
        hatch(vec![square(78.0, 46.0, 8.0)], stripes(46.0, 0.1)),
    ];
    let mut shapes = vec![
        Geometry::Polyline(square(0.0, 0.0, 100.0)),
        Geometry::Circle(Circle::new(at(50.0, 50.0), 40.0 * scale)),
    ];
    for shape in hatches {
        shapes.push(shape.map_err(|e| e.to_string())?);
    }
    let entities = shapes
        .into_iter()
        .map(|g| Entity::new(g, LayerId::ZERO))
        .collect();
    let mut doc = Document::new();
    doc.apply(Box::new(AddEntities::many("RULER", entities)))
        .map_err(|e| e.to_string())?;

    let zoom = Zoom::Fixed(Ratio::new(1.0, scale));
    let paper = Paper::new(420.0, 297.0);
    let placed =
        Placed::new(doc.shown_bbox(), paper, 10.0, zoom, true).map_err(|e| e.to_string())?;
    let pen = Pen {
        width: 0.18,
        ink: Ink::Black,
    };
    Ok(Sheet::new(&doc, placed, pen, false))
}
