//! DXF を開いて、図面に置かれた文字（寸法の文字も）を 1 つずつ書き出す。
//!
//! `tools/dxf_corpus/compare_text.py` が、別の実装の読んだ文字と突き合わせるのに使う。
//!
//! 使い方: `cargo run -p cad-core --example dump_text -- 図面.dxf`
//!
//! 最初の行は、開くのにかかった時間 \[ms\] と、警告の数。その後に警告が 1 行ずつ。続いて 1 行に 1 つ、
//! タブ区切りで、字の枠（最初の行の大文字の上端から、最後の行のベースラインまで）の左下・右下・左上の座標、
//! 大文字の高さ、行の数、中身（改行は `\n`、`\` は `\\`）。

use cad_core::component::resolve;
use cad_core::dxf::read;
use cad_core::geom::Point2;
use cad_core::{Geometry, Text};
use std::error::Error;
use std::fmt::Write;
use std::path::PathBuf;
use std::time::Instant;

fn main() -> Result<(), Box<dyn Error>> {
    let path = std::env::args_os()
        .nth(1)
        .ok_or("DXF のパスを渡してください")?;
    let start = Instant::now();
    let report = read::read_from_file(&PathBuf::from(path))?;
    let mut out = format!(
        "{:.1}\t{}\n",
        start.elapsed().as_secs_f64() * 1000.0,
        report.warnings.len()
    );
    for warning in &report.warnings {
        writeln!(out, "{}", escaped(warning))?;
    }
    let doc = &report.document;
    for (_, entity) in doc.entities().iter() {
        let geoms = match &entity.geom {
            Geometry::Instance(instance) => resolve(instance, doc.definitions()),
            other => vec![other.clone()],
        };
        for geom in &geoms {
            match geom {
                Geometry::Text(text) => row(text, &mut out)?,
                Geometry::Dimension(dim) => row(&dim.parts().text, &mut out)?,
                _ => {}
            }
        }
    }
    print!("{out}");
    Ok(())
}

fn escaped(text: &str) -> String {
    text.replace('\\', r"\\").replace('\n', r"\n")
}

fn row(text: &Text, out: &mut String) -> std::fmt::Result {
    let lines = text.layout().lines;
    let (first, last) = (lines[0], lines[lines.len() - 1]);
    let left = lines.iter().map(|l| l.origin.x);
    let left = left.fold(f64::INFINITY, f64::min);
    let right = lines.iter().map(|l| l.origin.x + l.width);
    let right = right.fold(f64::NEG_INFINITY, f64::max);
    for local in [
        Point2::new(left, last.origin.y),
        Point2::new(right, last.origin.y),
        Point2::new(left, first.origin.y + text.height),
    ] {
        let p = text.to_model(local);
        write!(out, "{}\t{}\t", p.x, p.y)?;
    }
    let (height, count) = (text.height, lines.len());
    writeln!(out, "{height}\t{count}\t{}", escaped(&text.content))
}
