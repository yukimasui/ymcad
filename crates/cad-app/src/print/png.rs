//! 紙 1 枚を PNG にする。SVG（`cad_core::pdf::write_svg`）を resvg で描くので、SVG と同じ絵になる。

use cad_core::pdf::{write_svg, Paper, Sheet, SvgSize};
use resvg::tiny_skia::{Color, Pixmap, Transform};
use resvg::usvg;

const MM_PER_INCH: f64 = 25.4;

/// 作れる画像の画素の数。描く間は、1 画素に 4 バイトを 3 枚ぶんまで使う（切り抜くとき。約 1.2 GB。
/// 図形 10 万個を A0 の 254 dpi で描いて、測った最大は 1.4 GB）。
const MOST_PIXELS: f64 = 1.0e8;

/// 描ける線と塗りの数。usvg が読む要素の数の上限（100 万）より、少し手前。
const MOST_MARKS: usize = 999_000;

/// 画像の大きさ [画素]。
///
/// # Errors
///
/// 大きすぎて作れないとき。直し方。
pub fn size(paper: Paper, dpi: f64) -> Result<(u32, u32), String> {
    let px = |mm: f64| (mm / MM_PER_INCH * dpi).round().max(1.0);
    let (width, height) = (px(paper.width), px(paper.height));
    let whole = |v: f64| format!("{v}").parse::<u32>().ok();
    match (whole(width), whole(height)) {
        (Some(w), Some(h)) if width * height <= MOST_PIXELS => Ok((w, h)),
        _ => {
            let square_inches = paper.width * paper.height / (MM_PER_INCH * MM_PER_INCH);
            let most = (MOST_PIXELS / square_inches).sqrt().floor();
            Err(format!(
                "画像が大きすぎます（{width}×{height} 画素）。解像度を {most} dpi 以下にしてください"
            ))
        }
    }
}

/// `sheet` を PNG にする。`clear` なら紙の所を透明に、そうでなければ白にする。
///
/// # Errors
///
/// 大きすぎる・図形が多すぎるとき。理由。
pub fn write(sheet: &Sheet, dpi: f64, clear: bool) -> Result<Vec<u8>, String> {
    let (width, height) = size(sheet.placed.paper, dpi)?;
    if sheet.marks.len() > MOST_MARKS {
        return Err("図形が多すぎます。範囲を狭めるか、SVG か PDF にしてください".to_owned());
    }
    let svg = write_svg(sheet, "", SvgSize::Pixels(width, height), false);
    let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).map_err(|e| e.to_string())?;
    drop(svg);
    let mut picture = Pixmap::new(width, height).ok_or("画像の大きさが使えません")?;
    if !clear {
        picture.fill(Color::WHITE);
    }
    resvg::render(&tree, Transform::identity(), &mut picture.as_mut());
    drop(tree);
    encode(&picture, dpi, clear).map_err(|e| e.to_string())
}

/// PNG のバイト列。解像度も書くので、文書に貼ると紙の上の大きさで出る。
fn encode(picture: &Pixmap, dpi: f64, clear: bool) -> Result<Vec<u8>, png::EncodingError> {
    use std::io::Write as _;

    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, picture.width(), picture.height());
    encoder.set_color(if clear {
        png::ColorType::Rgba
    } else {
        png::ColorType::Rgb
    });
    encoder.set_depth(png::BitDepth::Eight);
    let per_meter = (dpi / MM_PER_INCH * 1000.0).round();
    encoder.set_pixel_dims(format!("{per_meter}").parse().ok().map(|per_meter| {
        png::PixelDimensions {
            xppu: per_meter,
            yppu: per_meter,
            unit: png::Unit::Meter,
        }
    }));
    let mut writer = encoder.write_header()?;
    let mut stream = writer.stream_writer()?;
    // 1 行ずつ渡す。全部を写すと、メモリが倍要る。
    let row = picture.data().len() / 4 / usize::try_from(picture.height()).unwrap_or(1);
    let mut line = Vec::new();
    for pixels in picture.pixels().chunks(row) {
        line.clear();
        for pixel in pixels {
            let color = pixel.demultiply();
            line.extend([color.red(), color.green(), color.blue()]);
            if clear {
                line.push(color.alpha());
            }
        }
        stream.write_all(&line)?;
    }
    stream.finish()?;
    writer.finish()?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_core::command::AddEntities;
    use cad_core::geom::{Aabb, Line, Point2, Xline};
    use cad_core::pdf::{Ink, Pen, Placed, Ratio, Zoom};
    use cad_core::{Document, Entity, Geometry, LayerId};

    const POSTCARD: Paper = Paper::new(148.0, 100.0);
    /// 1mm が 10 画素。
    const DPI: f64 = 254.0;

    /// 読み戻した画像。
    struct Image {
        width: usize,
        height: usize,
        channels: usize,
        per_meter: Option<u32>,
        data: Vec<u8>,
    }

    impl Image {
        fn read(bytes: &[u8]) -> Self {
            let mut reader = png::Decoder::new(bytes).read_info().expect("読める");
            let mut data = vec![0; reader.output_buffer_size()];
            let frame = reader.next_frame(&mut data).expect("読める");
            let dims = reader.info().pixel_dims;
            Self {
                width: usize::try_from(frame.width).expect("小さい"),
                height: usize::try_from(frame.height).expect("小さい"),
                channels: frame.color_type.samples(),
                per_meter: dims.map(|d| d.xppu),
                data,
            }
        }

        fn at(&self, x: usize, y: usize) -> &[u8] {
            let start = (y * self.width + x) * self.channels;
            &self.data[start..start + self.channels]
        }

        /// `y` の行で、線のある所の左端と右端。
        fn dark_span(&self, y: usize) -> Option<(usize, usize)> {
            let mut dark = (0..self.width).filter(|x| self.at(*x, y)[0] < 128);
            let first = dark.next()?;
            Some((first, dark.next_back().unwrap_or(first)))
        }
    }

    fn sheet(shapes: Vec<Geometry>, area: Aabb, only_area: bool) -> Sheet {
        let mut doc = Document::new();
        let on_zero = |g| Entity::new(g, LayerId::ZERO);
        let entities = shapes.into_iter().map(on_zero).collect();
        doc.apply(Box::new(AddEntities::many("ADD", entities)))
            .expect("足せる");
        let zoom = Zoom::Fixed(Ratio::new(1.0, 1.0));
        let placed = Placed::new(area, POSTCARD, 5.0, zoom, true).expect("置ける");
        let pen = Pen {
            width: 0.5,
            ink: Ink::Black,
        };
        Sheet::new(&doc, placed, pen, only_area)
    }

    fn line(x0: f64, y0: f64, x1: f64, y1: f64) -> Geometry {
        Geometry::Line(Line::new(Point2::new(x0, y0), Point2::new(x1, y1)))
    }

    fn area(width: f64, height: f64) -> Aabb {
        Aabb::new(Point2::ORIGIN, Point2::new(width, height))
    }

    /// 100mm の線が 100mm で、上のものは上に出る。貼ったときの大きさのために、解像度も書く。
    #[test]
    fn a_100mm_line_is_1000_pixels_at_254_dpi() {
        let shapes = vec![line(0.0, 0.0, 100.0, 0.0), line(0.0, 50.0, 60.0, 50.0)];
        let sheet = sheet(shapes, area(100.0, 50.0), false);
        let image = Image::read(&write(&sheet, DPI, false).expect("作れる"));
        assert_eq!((image.width, image.height), (1480, 1000));
        assert_eq!(image.channels, 3);
        assert_eq!(image.per_meter, Some(10_000));
        // 端は、線の太さの半分（2.5 画素）ずつ丸く出る。
        let (left, right) = image.dark_span(750).expect("下の線");
        assert!(left.abs_diff(238) <= 1 && right.abs_diff(1242) <= 1);
        let (left, right) = image.dark_span(250).expect("上の線");
        assert!(left.abs_diff(238) <= 1 && right.abs_diff(842) <= 1);
        assert_eq!(image.at(0, 0), [255; 3]);
    }

    #[test]
    fn the_background_can_be_clear() {
        let sheet = sheet(vec![line(0.0, 0.0, 100.0, 0.0)], area(100.0, 0.0), false);
        let image = Image::read(&write(&sheet, DPI, true).expect("作れる"));
        assert_eq!(image.at(0, 0), [0; 4]);
        assert_eq!(image.at(740, 500), [0, 0, 0, 255]);
    }

    /// 紙の端まで伸びる線は画像の端まで、選んだ範囲の外へ出る線は範囲の縁まで描く。
    #[test]
    fn lines_are_cut_at_the_paper_or_at_the_chosen_area() {
        let shapes = || {
            let through = Xline::horizontal(Point2::new(0.0, 5.0));
            vec![Geometry::Xline(through), line(0.0, 0.0, 100.0, 10.0)]
        };
        let span = |only_area| {
            let sheet = sheet(shapes(), area(100.0, 10.0), only_area);
            let image = Image::read(&write(&sheet, DPI, false).expect("作れる"));
            image.dark_span(500).expect("線がある")
        };
        assert_eq!(span(false), (0, 1479));
        let (left, right) = span(true);
        assert!(left.abs_diff(238) <= 1 && right.abs_diff(1242) <= 1);
    }

    /// 勧めた解像度なら、かならず作れる。
    #[test]
    fn the_suggested_resolution_is_small_enough() {
        assert_eq!(size(Paper::new(420.0, 297.0), 300.0), Ok((4961, 3508)));
        for paper in [Paper::new(1189.0, 841.0), Paper::new(5080.0, 5080.0)] {
            let why = size(paper, 1200.0).expect_err("大きすぎる");
            let most = why.split("解像度を ").nth(1).expect("直し方がある");
            let most: f64 = most.split(' ').next().unwrap().parse().expect("数");
            assert!(crate::print::PrintSettings::RESOLUTIONS.contains(&most));
            assert!(size(paper, most).is_ok(), "{most}");
        }
    }
}
