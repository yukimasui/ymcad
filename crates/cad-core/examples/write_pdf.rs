//! 検証用の PDF を書き出す。`tools/validate_pdf.py` に食わせて、紙の上の大きさを画像で測る。
//!
//! ```sh
//! cargo run -p cad-core --example write_pdf -- ruler.pdf 50
//! python3 tools/validate_pdf.py ruler.pdf --paper 420x297 --ruler
//! ```
//!
//! 図は、紙の上で 100mm の正方形と、その真ん中の半径 40mm の円（A3 横の真ん中）。数字は尺度の分母で、
//! 図面のほうをその倍率で大きく描く（どの尺度でも、紙の上では同じ図になる）。

use std::process::ExitCode;

use cad_core::command::AddEntities;
use cad_core::geom::{Circle, Point2, Polyline};
use cad_core::pdf::{self, Ink, Paper, Pen, Placed, Ratio, Sheet, Zoom};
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
    let result = ruler(scale)
        .and_then(|bytes| std::fs::write(path, bytes).map_err(|e| format!("書けません: {e}")));
    if let Err(why) = result {
        eprintln!("{why}");
        return ExitCode::FAILURE;
    }
    println!("書き出しました: {path}");
    ExitCode::SUCCESS
}

fn ruler(scale: f64) -> Result<Vec<u8>, String> {
    let at = |x: f64, y: f64| Point2::new(x * scale, y * scale);
    let shapes = [
        Geometry::Polyline(Polyline::rectangle(at(0.0, 0.0), at(100.0, 100.0))),
        Geometry::Circle(Circle::new(at(50.0, 50.0), 40.0 * scale)),
    ];
    let entities = shapes.map(|g| Entity::new(g, LayerId::ZERO)).to_vec();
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
    Ok(pdf::write(&Sheet::new(&doc, placed, pen, false), "定規"))
}
