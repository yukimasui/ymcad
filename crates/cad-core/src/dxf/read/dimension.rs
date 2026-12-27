//! 寸法（`DIMENSION`）を、寸法の図形として読む（ADR-0085）。
//!
//! 測る点と寸法スタイルから寸法を作り、ファイルの中の絵（`*D1` などのブロック）と比べる（[`look`]）。同じに見える
//! ものだけを寸法にする。ほかは、絵のまま線と文字にする（ADR-0078）。開いただけで、値や見た目が変わらないように。

mod look;

use super::dim_style::{self, DimLook};
use super::range::is_sound;
use super::{curve, deg_to_rad, mtext, Reader, Record};
use crate::component::Placement;
use crate::dimension::{ArrowShape, DimShape, DimStyle, Dimension, TextPlace};
use crate::dxf::{encoding, DIM_APP};
use crate::entity::Geometry;
use crate::geom::tolerance::{eq_angle, eq_len, is_zero_len};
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
    /// 文字の真ん中。
    text_center: Option<Point2>,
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
        arrows.insert(0, (arrow, look.number(41)));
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

    let is_moved = flags & 128 != 0;
    let text_center = point(11);
    Some(Proposal {
        is_plain: is_drawable(&dim)
            && is_plain(record, &look, &dim)
            && (!is_moved || text_center.is_some()),
        dim,
        arrows,
        is_moved,
        text_center,
        color: match u8::try_from(look.choice(176)) {
            Ok(0) => None,
            Ok(number) => Some(ColorSpec::Aci(AciColor(number))),
            Err(_) => Some(ColorSpec::ByLayer),
        },
    })
}

/// 絵が無くても、値の書き方と形が決まる寸法か。寸法の図形で表せない指定があれば `false`。
fn is_plain(record: &Record<'_>, look: &DimLook<'_>, dim: &Dimension) -> bool {
    /// 形を縛るための寸法（寸法拘束）を置くレイヤ。CAD が隠しているもので、図面には出ない。
    const CONSTRAINTS: &str = "ADSK_CONSTRAINTS";
    let layer = record.find(8).map_or("", |p| p.value.trim());
    if layer.trim_start_matches('*').to_uppercase() == CONSTRAINTS {
        return false;
    }
    // 指しているスタイルがファイルに無ければ、値の書き方も大きさも分からない。`STANDARD` は、どの CAD にもある。
    let name = record.find(3).map_or("", |p| p.value.trim());
    if !look.has_style() && !name.is_empty() && !name.eq_ignore_ascii_case("STANDARD") {
        return false;
    }
    // 公差・許容限界・隠した線・併記・度でない角度。
    let extras = [71, 72, 75, 76, 170, 275, 281, 282];
    let has_no_extra = extras.iter().all(|code| look.choice(*code) == 0);
    // 斜めの補助線（52）と、回した文字（53）。どちらも度で、小数で書く。
    let is_straight = [52, 53].iter().all(|code| {
        let turn = record.find(*code).map_or(0.0, curve::number);
        eq_angle(deg_to_rad(turn), 0.0)
    });
    // 小数で書く。古い版は、単位を別の番号（270）で持つ。
    let is_decimal = if look.written(277).is_none() && look.written(270).is_some() {
        look.choice(270) == 2
    } else {
        matches!(look.choice(277), 2 | 6)
    };
    // 45 は、値を丸める幅。
    let is_exact = is_zero_len(look.number(45));
    has_no_extra && is_straight && is_decimal && is_exact && is_written_alike(look, dim)
}

/// 測った値の、小数点の字と先頭の 0 が、ymcad の書き方と同じになるか。
fn is_written_alike(look: &DimLook<'_>, dim: &Dimension) -> bool {
    if dim.text.as_ref().is_some_and(|text| !text.contains("<>")) {
        return true;
    }
    let value = Dimension::new(dim.shape, dim.style).label();
    // 0 は、書いていないのと同じ。
    let has_other_point = !matches!(look.choice(278), 0 | 46);
    // 4 は、0.5 を .5 と書く印。
    let drops_zero = look.choice(78) & 4 != 0;
    let digits = value.trim_start_matches(|c: char| !c.is_ascii_digit());
    !(has_other_point && value.contains('.') || drops_zero && digits.starts_with("0."))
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
    let digits = |code: i32| {
        let digits = u8::try_from(look.choice(code)).ok()?;
        Some(digits.min(DimStyle::MAX_DECIMALS))
    };
    let decimals = digits(271).unwrap_or(0);
    let [arrow, tick] = [41, 142].map(|code| look.number(code));
    let factor = look.number(144);
    let style = DimStyle {
        text_height: look.number(140),
        arrow_size: arrow,
        arrow: ArrowShape::Filled,
        ext_offset: look.number(42),
        ext_overrun: look.number(44),
        // 負は、文字を枠で囲む印。枠があれば、絵と合わない。
        text_gap: look.number(147).abs(),
        // 補助線の外の文字の向き（74）は見ない。外と中で違うものは、絵と合わなければ寸法にしない。
        text_place: match (look.choice(77), look.choice(73)) {
            (0, 0) => TextPlace::Between,
            (0, _) => TextPlace::Level,
            _ => TextPlace::Above,
        },
        scale: dim_style::scale(look.text(40)),
        decimals,
        // 負は、長さと同じ桁にする印。
        angle_decimals: digits(179).unwrap_or(decimals),
        // 8 は、小数の末尾の 0 を消す印。
        trim_zeros: look.choice(78) & 8 != 0,
        thousands: false,
        // 負の倍率は、用紙に置いた寸法だけに掛ける。
        measure_factor: if factor > 0.0 { factor } else { 1.0 },
    };

    // 両端で違う形（173）なら、1 つ目。版によって、ハンドルか名前で指す。
    let [by_handle, by_name] = if look.choice(173) == 1 {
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
        if !self.is_plain {
            return None;
        }
        let scale = common_scale(placements)?;
        let mut dim = self.dim.clone();
        enlarge(&mut dim.style, scale);
        if let Some(center) = self.text_center.filter(|_| self.is_moved) {
            dim = look::with_center(dim, center, look::main_placement(placements, scale))?;
        }
        is_drawable(&dim).then_some(dim)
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
        self.is_plain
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
