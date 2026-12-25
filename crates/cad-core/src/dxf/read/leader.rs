//! 引き出し線（`LEADER`・`MULTILEADER`）を、折れ線・矢印の輪郭・文字にする（ADR-0078・0080）。

use std::collections::HashMap;

use super::curve::{self, Budget};
use super::mtext::Source;
use super::text::{Outcome, Styles};
use super::{CommonAttrs, Pair, Reader, Record};
use crate::entity::Geometry;
use crate::geom::{Line, Point2, Polyline, Vec2};
use crate::layer::{AciColor, ColorSpec};

/// 寸法スタイルのうち、引き出し線の見た目を決めるもの。書いていないものは `None`。
#[derive(Clone, Copy, Default)]
struct DimStyle {
    /// 全体の倍率（`DIMSCALE`）。
    scale: Option<f64>,
    /// 矢印の長さ（`DIMASZ`）。
    arrow: Option<f64>,
    /// 線の色（`DIMCLRD`）。0 は、引き出し線の色に従う。
    color: Option<i32>,
}

impl DimStyle {
    /// 値を 1 つ受け取る。グループコードは、寸法スタイルの表の番号。
    fn take(&mut self, code: i32, value: Pair<'_>) {
        match code {
            40 => self.scale = Some(curve::number(value)),
            41 => self.arrow = Some(curve::number(value)),
            176 => self.color = value.value.parse().ok(),
            _ => {}
        }
    }

    /// 書いていないものを、`base` で補う。
    fn or(self, base: Self) -> Self {
        Self {
            scale: self.scale.or(base.scale),
            arrow: self.arrow.or(base.arrow),
            color: self.color.or(base.color),
        }
    }

    /// 矢印の長さ。どこにも書いていなければ、CAD の初期値。
    fn arrow_length(self) -> f64 {
        // 0 は「用紙に合わせる」の印で、倍率ではない。
        let scale = self.scale.filter(|scale| *scale != 0.0);
        self.arrow.unwrap_or(0.18) * scale.unwrap_or(1.0)
    }
}

/// 図面の寸法スタイル。
#[derive(Default)]
pub(super) struct DimStyles {
    /// ヘッダに書いてある、今の設定。
    header: DimStyle,
    /// 名前（大文字にそろえたもの）→ スタイル。
    by_name: HashMap<String, DimStyle>,
}

impl DimStyles {
    /// `DIMSTYLE` テーブルの 1 レコード。
    pub(super) fn add(&mut self, record: &Record<'_>) {
        let mut style = DimStyle::default();
        for &p in &record.attrs {
            style.take(p.code, p);
        }
        if let Some(name) = record.find(2) {
            self.by_name.insert(name.value.to_uppercase(), style);
        }
    }

    /// ヘッダの変数 1 つ。
    pub(super) fn take_header(&mut self, name: &str, value: Pair<'_>) {
        let code = match name {
            "$DIMSCALE" => 40,
            "$DIMASZ" => 41,
            "$DIMCLRD" => 176,
            _ => return,
        };
        self.header.take(code, value);
    }

    /// 引き出し線の見た目。スタイル（3）の値を、図形に付けた上書き（拡張データの `DSTYLE`）で置き換える。
    fn of(&self, record: &Record<'_>) -> DimStyle {
        let mut own = DimStyle::default();
        let is_start = |p: &&Pair<'_>| (p.code, p.value) == (1000, "DSTYLE");
        let mut overrides = record.attrs.iter().skip_while(|p| !is_start(p));
        // 番号（1070）と値が、交互に並ぶ。
        while let Some(code) = overrides.by_ref().find(|p| p.code == 1070) {
            let (Ok(code), Some(value)) = (code.value.parse(), overrides.next()) else {
                break;
            };
            own.take(code, *value);
        }
        let name = record.find(3).map(|p| p.value.trim().to_uppercase());
        let style = name.and_then(|name| self.by_name.get(&name));
        let style = style.map_or(self.header, |style| DimStyle {
            // スタイルに書いていない色は、引き出し線の色に従う印。ヘッダの色は、これから描く寸法のもの。
            color: style.color.or(Some(0)),
            ..style.or(self.header)
        });
        own.or(style)
    }
}

/// 組が、グループコード `code`（x）と `code + 10`（y）で書く点のものなら、`points` に足す。
fn take_point(points: &mut Vec<Point2>, p: Pair<'_>, code: i32) {
    if p.code == code || p.code == code + 10 {
        curve::add_point(points, p, p.code == code);
    }
}

/// `LEADER` を線にする。点が足りなければ `None`。
pub(super) fn leader(
    reader: &mut Reader<'_>,
    record: &Record<'_>,
    common: &mut CommonAttrs,
) -> Option<Vec<Geometry>> {
    let style = reader.dim_styles.of(record);
    match style.color.map(u8::try_from) {
        Some(Ok(aci @ 1..)) => {
            common.color = ColorSpec::Aci(AciColor(aci));
            common.looks.is_byblock = false;
            common.looks.is_recolored = false;
        }
        // 256 は、レイヤの色。
        Some(Err(_)) => common.color = ColorSpec::ByLayer,
        Some(Ok(0)) | None => {}
    }
    let mut points = Vec::new();
    for &p in &record.attrs {
        take_point(&mut points, p, 10);
    }
    // 書いていなければ、矢印がある。
    let has_arrow = record.find(71).is_none() || record.is_set(71);
    let arrow = if has_arrow { style.arrow_length() } else { 0.0 };
    draw(&points, record.is_set(72), arrow, &mut reader.curves)
}

/// 引き出し線 1 本。最初の点に、長さ `arrow` の矢印を付ける（0 なら付けない）。
fn draw(
    points: &[Point2],
    is_curved: bool,
    arrow: f64,
    curves: &mut Budget,
) -> Option<Vec<Geometry>> {
    let line = match points {
        [] | [_] => return None,
        [a, b] => Geometry::Line(Line::new(*a, *b)),
        _ if is_curved => curve::through(points, curves)?,
        _ => Geometry::Polyline(Polyline::new(points.to_vec(), false)),
    };
    let first = points[1] - points[0];
    let mut drawn = vec![line];
    // 短すぎる線には、CAD も矢印を付けない。
    if arrow > 0.0 && first.len() >= 2.0 * arrow {
        let back = first / first.len() * arrow;
        let base = points[0] + back;
        let side = back.perp() / 6.0;
        let triangle = vec![points[0], base + side, base - side];
        drawn.push(Geometry::Polyline(Polyline::new(triangle, true)));
    }
    Some(drawn)
}

/// `MULTILEADER` を、線と文字にする。どちらも無ければ `None`。
///
/// 文字の代わりのブロックは出さない。図形の中に、入れ子の組が文字の印（`LEADER{`）で書かれている。文字の色は、
/// 線と同じにする。
pub(super) fn multileader(
    reader: &mut Reader<'_>,
    record: &Record<'_>,
    common: &mut CommonAttrs,
) -> Option<Vec<Geometry>> {
    /// いま読んでいる組。
    enum Part {
        /// 図形そのもの。
        Whole,
        /// `CONTEXT_DATA{`
        Context,
        /// `LEADER{`。同じ所に集まる何本かの線。
        Leader,
        /// `LEADER_LINE{`
        Line,
    }
    /// 同じ所に集まる、何本かの線。
    #[derive(Default)]
    struct Leader {
        lines: Vec<Vec<Point2>>,
        /// 線が集まる点（1 つ）。
        end: Vec<Point2>,
        /// そこから文字へ続く、水平の部分の向き（1 つ）と長さ。
        landing: Vec<Point2>,
        landing_length: f64,
    }

    let mut part = Part::Whole;
    let mut leaders: Vec<Leader> = Vec::new();
    let mut label = Label::default();
    let mut arrow = 0.0;
    // 1 = 折れ線、2 = 曲線、0 = 線なし。
    let (mut line_type, mut has_landing) = (1, true);
    for &p in &record.attrs {
        match (&part, p.code, p.value) {
            (Part::Whole, 300, "CONTEXT_DATA{") => part = Part::Context,
            (Part::Whole, 170, value) => line_type = value.parse().unwrap_or(1),
            (Part::Whole, 291, value) => has_landing = value != "0",
            (Part::Context, 302, "LEADER{") => {
                part = Part::Leader;
                leaders.push(Leader::default());
            }
            (Part::Context, 140, _) => arrow = curve::number(p),
            (Part::Context, 301, "}") => part = Part::Whole,
            (Part::Context, ..) => label.take(p),
            (Part::Leader, 303, "}") => part = Part::Context,
            (Part::Line, 305, "}") => part = Part::Leader,
            (Part::Leader | Part::Line, ..) => {
                let leader = leaders.last_mut()?;
                // 304 は文字の中身にも使うので、前後の空白を残して読んでいる。
                match (&part, p.code, p.value.trim()) {
                    (Part::Leader, 304, "LEADER_LINE{") => {
                        part = Part::Line;
                        leader.lines.push(Vec::new());
                    }
                    (Part::Leader, 40, _) => leader.landing_length = curve::number(p),
                    (Part::Leader, ..) => {
                        take_point(&mut leader.end, p, 10);
                        take_point(&mut leader.landing, p, 11);
                    }
                    _ => take_point(leader.lines.last_mut()?, p, 10),
                }
            }
            _ => {}
        }
    }

    let is_curved = line_type == 2;
    if line_type == 0 {
        leaders.clear();
    }
    let mut drawn = Vec::new();
    for leader in leaders {
        let end = leader.end.first().copied();
        // 文字に届く点。向きが書いていなければ、右。
        let along = leader.landing.first().map(|p| *p - Point2::ORIGIN);
        let along = along.and_then(Vec2::normalized).unwrap_or(Vec2::X);
        let last = end.map(|end| end + along * leader.landing_length);
        let bends = has_landing && !is_curved;
        let lines = leader.lines.into_iter().filter(|line| !line.is_empty());
        for (i, mut points) in lines.enumerate() {
            if bends {
                points.extend(end);
            }
            // 水平の部分は、何本集まっていても 1 つ。付けない設定なら、どの線も文字までまっすぐ届く。
            if i == 0 || !bends {
                points.extend(last.filter(|last| points.last() != Some(last)));
            }
            drawn.extend(
                draw(&points, is_curved, arrow, &mut reader.curves)
                    .into_iter()
                    .flatten(),
            );
        }
    }
    drawn.extend(label.text(&reader.text_styles, common));
    (!drawn.is_empty()).then_some(drawn)
}

/// `MULTILEADER` の文字。
#[derive(Default)]
struct Label {
    content: String,
    at: Vec<Point2>,
    along: Vec<Point2>,
    height: f64,
    wrap: f64,
    spacing: f64,
    is_exact: bool,
    /// 文字スタイルのハンドル。
    style: String,
    /// 1 = 左、2 = 中央、3 = 右。
    side: i32,
}

impl Label {
    /// `CONTEXT_DATA{` の組 1 つを受け取る。
    fn take(&mut self, p: Pair<'_>) {
        take_point(&mut self.at, p, 12);
        take_point(&mut self.along, p, 13);
        match p.code {
            304 => self.content = p.value.to_owned(),
            41 => self.height = curve::number(p),
            43 => self.wrap = curve::number(p),
            45 => self.spacing = curve::number(p),
            170 => self.is_exact = p.value == "2",
            340 => p.value.clone_into(&mut self.style),
            171 => self.side = p.value.parse().unwrap_or(1),
            _ => {}
        }
    }

    /// 文字の図形。位置や大きさの決まらないものと、見える字の無いものは `None`。
    fn text(self, styles: &Styles, common: &mut CommonAttrs) -> Option<Geometry> {
        let along = self.along.first().map(|p| *p - Point2::ORIGIN);
        let source = Source {
            content: self.content,
            position: *self.at.first()?,
            along: along.and_then(Vec2::normalized).unwrap_or(Vec2::X),
            height: Some(self.height).filter(|height| *height > 0.0)?,
            style: styles.by_handle(&self.style),
            // 基準点は、いつも 1 行目の上。
            attachment: self.side.clamp(1, 3),
            wrap: self.wrap,
            spacing: self.spacing,
            is_exact: self.is_exact,
            extent: None,
            has_own_color: false,
            lift: styles.lift,
        };
        match source.to_text(common) {
            Outcome::Read(text) => Some(Geometry::Text(text)),
            Outcome::Blank | Outcome::Broken => None,
        }
    }
}
