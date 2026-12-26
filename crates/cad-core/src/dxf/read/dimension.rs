//! 寸法（`DIMENSION`）を、寸法の図形として読む（ADR-0085）。
//!
//! 測る点と寸法スタイルから寸法を作り、ファイルの中の絵（`*D1` などのブロック）と比べる（[`look`]）。同じに見える
//! ものだけを寸法にする。ほかは、絵のまま線と文字にする（ADR-0078）。開いただけで、値や見た目が変わらないように。

mod look;

use super::dim_style::{self, DimLook};
use super::range::is_sound;
use super::{curve, deg_to_rad, mtext, Reader, Record};
use crate::component::Placement;
use crate::dimension::{ArrowShape, DimShape, DimStyle, Dimension};
use crate::dxf::{encoding, DIM_APP};
use crate::entity::Geometry;
use crate::geom::tolerance::{eq_len, is_zero_len};
use crate::geom::{Point2, Vec2};
use crate::layer::{AciColor, ColorSpec};

pub(super) use look::Picture;

/// ファイルに書いてあることから作った寸法。寸法にするかは、絵を見て決める。
pub(super) struct Proposal {
    /// 矢印は、いちばん確からしい形。文字は、決まりどおりの場所。
    dim: Dimension,
    /// ほかにありうる、矢印の形と大きさ。
    arrows: Vec<(ArrowShape, f64)>,
    /// 文字を、決まりと違う場所へ動かしてある。
    is_moved: bool,
    /// 絵が無くても、値と形が決まる。
    is_plain: bool,
    /// 寸法線の色（`DIMCLRD`）。`None` は、図形の色に従う。
    color: Option<ColorSpec>,
}

/// `DIMENSION` 1 つ。寸法の図形に無い種類（座標寸法など）か、測る点が足りなければ `None`。
pub(super) fn parse(reader: &Reader<'_>, record: &Record<'_>) -> Option<Proposal> {
    if record.kind != "DIMENSION" {
        return None;
    }
    let point = |code: i32| {
        let [x, y] = [code, code + 10].map(|code| record.find(code).map(curve::number));
        Some(Point2::new(x?, y?))
    };
    let flags = record.number(70);
    let shape = match flags & 7 {
        kind @ (0 | 1) => DimShape::Linear {
            a: point(13)?,
            b: point(14)?,
            angle: (kind == 0).then(|| deg_to_rad(record.find(50).map_or(0.0, curve::number))),
            line_at: point(10)?,
        },
        2 => between_lines(
            [point(13)?, point(14)?],
            [point(15)?, point(10)?],
            point(16)?,
        )?,
        3 => {
            let on = point(15)?;
            let center = point(10)?.lerp(on, 0.5);
            DimShape::Diameter { center, on }
        }
        4 => DimShape::Radius {
            center: point(10)?,
            on: point(15)?,
        },
        5 => DimShape::Angular {
            vertex: point(15)?,
            a: point(13)?,
            b: point(14)?,
            arc_at: point(10)?,
        },
        _ => return None,
    };

    let look = reader.dim_styles.of(record);
    let (mut style, mut arrows) = style(&look);
    let own = own_style(record, style);
    if let Some((arrow, own)) = own {
        style = own;
        // 自分で書いた大きさは、読み替えない。
        arrows.insert(0, (arrow, look.number(41).unwrap_or(style.arrow_size)));
    }
    let (arrow, arrow_size) = arrows.remove(0);
    let mut dim = Dimension::new(
        shape,
        DimStyle {
            arrow,
            arrow_size,
            ..style
        },
    );
    let raw = encoding::unescape(record.find(1).map_or("", |p| p.value));
    dim.text = if own.is_some() {
        // ymcad は、書式の記号を使わない。`{` は、その字。
        Some(raw.replace("\\P", "\n")).filter(|text| !text.is_empty() && text != "<>")
    } else {
        template(&raw, look.text(3).unwrap_or(""))?
    };

    // 公差・許容限界・隠した線・併記・度でない角度。
    let extras = [71, 72, 75, 76, 170, 275, 281, 282];
    let has_no_extra = extras.iter().all(|c| look.choice(*c).unwrap_or(0) == 0);
    // 斜めの補助線（52）と、回した文字（53）。
    let is_straight = [52, 53].iter().all(|code| record.number(*code) == 0);
    Some(Proposal {
        dim,
        arrows,
        is_moved: flags & 128 != 0,
        color: look
            .choice(176)
            .filter(|number| *number != 0)
            .map(|number| {
                u8::try_from(number).map_or(ColorSpec::ByLayer, |n| ColorSpec::Aci(AciColor(n)))
            }),
        is_plain: has_no_extra && is_straight && matches!(look.choice(277).unwrap_or(2), 2 | 6),
    })
}

/// 2 本の線の間の角度。`arc_at` は、弧が通る点。平行なら `None`。
fn between_lines(first: [Point2; 2], second: [Point2; 2], arc_at: Point2) -> Option<DimShape> {
    let [d1, d2] = [first, second].map(|[from, to]| to - from);
    let across = d1.cross(d2);
    if is_zero_len(across / (d1.len() * d2.len())) {
        return None;
    }
    let vertex = first[0] + d1 * ((second[0] - first[0]).cross(d2) / across);
    let toward = arc_at - vertex;
    // 弧への向きを、2 本の線の向きに分けた成分。符号が、角の辺の向き。
    let along = [toward.cross(d2) / across, d1.cross(toward) / across];
    let side = |[from, to]: [Point2; 2], d: Vec2, along: f64| {
        let d = d * along.signum();
        let reach = |p: Point2| (p - vertex).dot(d) / d.len();
        let far = if reach(from) > reach(to) { from } else { to };
        // 線が反対側にしか無ければ、弧の上の点を測る（補助線は出ない）。
        if reach(far) > 0.0 && !is_zero_len(reach(far)) {
            far
        } else {
            vertex + d * (toward.len() / d.len())
        }
    };
    Some(DimShape::Angular {
        vertex,
        a: side(first, d1, along[0]),
        b: side(second, d2, along[1]),
        arc_at,
    })
}

/// 出す文字のひな形。`raw` は図形の文字（1）、`post` は値に付ける字（`DIMPOST`）。
///
/// 内側の `None` は、測った値だけを出す。外側の `None` は、文字を出さない（空白だけを書いてある）。
#[allow(clippy::option_option)]
fn template(raw: &str, post: &str) -> Option<Option<String>> {
    let value = if post.contains("<>") {
        post.to_owned()
    } else {
        format!("<>{post}")
    };
    let raw = if raw.is_empty() { "<>" } else { raw };
    let content = mtext::plain(&raw.replace("<>", &value));
    let content = content.trim();
    (!content.is_empty()).then(|| Some(content.to_owned()).filter(|text| text != "<>"))
}

/// 見た目と、ありうる矢印の形と大きさ（確からしい順）。
fn style(look: &DimLook<'_>) -> (DimStyle, Vec<(ArrowShape, f64)>) {
    // どこにも書いていない値は、CAD の初期値。
    let size = |code, otherwise: f64| look.number(code).unwrap_or(otherwise);
    let base = DimStyle::default();
    let digits = |code: i32| {
        let digits = u8::try_from(look.choice(code)?).ok()?;
        (digits <= DimStyle::MAX_DECIMALS).then_some(digits)
    };
    let [arrow, tick] = [size(41, 0.18), size(142, 0.0)];
    let factor = size(144, 1.0);
    let style = DimStyle {
        text_height: size(140, 0.18),
        arrow_size: arrow,
        arrow: ArrowShape::Filled,
        ext_offset: size(42, 0.0625),
        ext_overrun: size(44, 0.18),
        // 負は、文字を枠で囲む印。枠があれば、絵と合わない。
        text_gap: size(147, 0.09).abs(),
        scale: dim_style::scale(look.text(40)),
        decimals: digits(271).unwrap_or(base.decimals),
        angle_decimals: digits(179).or(digits(271)).unwrap_or(base.angle_decimals),
        // 8 は、小数の末尾の 0 を消す印。
        trim_zeros: look.choice(78).unwrap_or(0) & 8 != 0,
        thousands: false,
        // 負の倍率は、用紙に置いた寸法だけに掛ける。
        measure_factor: if factor > 0.0 { factor } else { 1.0 },
    };

    // 両端で違う形（173）なら、1 つ目。版によって、ハンドルか名前で指す。
    let [by_handle, by_name] = if look.choice(173) == Some(1) {
        [343, 6]
    } else {
        [342, 5]
    };
    let name = look.block(by_handle).or(look.text(by_name));
    let name = name.unwrap_or("").trim_start_matches('_').to_uppercase();
    let shown = match name.as_str() {
        _ if tick > 0.0 => ArrowShape::Oblique,
        "OPEN" | "OPEN30" | "OPEN90" => ArrowShape::Open,
        "DOT" | "DOTSMALL" => ArrowShape::Dot,
        "OBLIQUE" | "ARCHTICK" => ArrowShape::Oblique,
        "NONE" => ArrowShape::None,
        _ => ArrowShape::Filled,
    };
    let others = ArrowShape::ALL.into_iter().filter(|shape| *shape != shown);
    let mut arrows = Vec::new();
    for shape in std::iter::once(shown).chain(others) {
        // 1 つ目は、ほかの CAD の描き方。2 つ目は、ymcad が書いたファイル。
        let sizes = match shape {
            ArrowShape::Oblique if tick > 0.0 => [8f64.sqrt() * tick, 2.0 * tick],
            ArrowShape::Oblique => [2f64.sqrt() * arrow, arrow],
            ArrowShape::Dot => [1.25 * arrow, arrow],
            ArrowShape::Filled | ArrowShape::Open | ArrowShape::None => [arrow; 2],
        };
        arrows.extend(sizes.map(|size| (shape, size)));
    }
    arrows.dedup();
    (style, arrows)
}

/// ymcad が書いた、R12 の寸法スタイルに無い設定（拡張データの [`DIM_APP`]）。矢印の形と、それを当てはめた見た目。
fn own_style(record: &Record<'_>, style: DimStyle) -> Option<(ArrowShape, DimStyle)> {
    let is_ours = |p: &super::Pair<'_>| (p.code, p.value) == (1001, DIM_APP);
    let start = record.attrs.iter().position(is_ours)?;
    let values = record.attrs[start + 1..].iter();
    let mut values = values.take_while(|p| p.code == 1070).map(|p| p.value);
    let mut next = || values.next()?.trim().parse::<u8>().ok();
    let arrow = *ArrowShape::ALL.get(usize::from(next()?))?;
    let own = DimStyle {
        decimals: next()?,
        angle_decimals: next()?,
        thousands: next()? != 0,
        ..style
    };
    own.validate().is_ok().then_some((arrow, own))
}

/// 倍率 `scale` で置く定義の中の寸法を、絵を引き伸ばしたのと同じ大きさ・同じ値になる見た目にする。
///
/// ymcad は、置いた大きさで測り直し、文字の大きさは変えない（ADR-0069）。
fn enlarge(style: &mut DimStyle, scale: f64) {
    if !eq_len(scale, 1.0) {
        style.scale = tidy(style.scale * scale);
        style.measure_factor = tidy(style.measure_factor / scale);
    }
}

/// 掛け算と、ファイルに書くときの丸めで出た端数を落とす。
fn tidy(value: f64) -> f64 {
    format!("{value:.10e}").parse().unwrap_or(value)
}

impl Proposal {
    /// 絵が無いファイルの寸法。`placements` は、図面での置かれ方（1 つ以上）。
    pub(super) fn without_picture(&self, placements: &[Placement]) -> Option<Dimension> {
        let scale = common_scale(placements)?;
        let mut dim = self.dim.clone();
        enlarge(&mut dim.style, scale);
        (self.is_plain && is_drawable(&dim)).then_some(dim)
    }

    /// 絵と同じに見える寸法。
    pub(super) fn with_picture(
        &self,
        picture: &Picture,
        placements: &[Placement],
    ) -> Option<Dimension> {
        let scale = common_scale(placements)?;
        look::fit(self, scale, picture, placements)
    }

    /// 絵が無いときの色。寸法の図形は 1 色なので、線の色にする。
    pub(super) fn color(&self) -> Option<ColorSpec> {
        self.color
    }

    /// 絵が無くても、寸法として読めるか。
    pub(super) fn is_plain(&self) -> bool {
        self.is_plain && is_drawable(&self.dim)
    }
}

/// 全部の置かれ方に共通の倍率。いろいろな倍率で置いた絵は、どれも同じ字なので、測り直す寸法にはできない。
fn common_scale(placements: &[Placement]) -> Option<f64> {
    let (first, others) = placements.split_first()?;
    let is_same = |p: &Placement| eq_len(p.scale / first.scale, 1.0);
    others.iter().all(is_same).then_some(first.scale)
}

/// 描ける寸法で、図面に置ける範囲にあるか。
fn is_drawable(dim: &Dimension) -> bool {
    dim.validate().is_ok() && is_sound(&Geometry::Dimension(Box::new(dim.clone())))
}
