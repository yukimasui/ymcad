//! 作った寸法と、ファイルの中の絵を比べる。

use super::{enlarge, is_drawable, tidy, Proposal};
use crate::component::{place, unplace, Placement};
use crate::dimension::{ArrowShape, DimFill, DimParts, DimStyle, Dimension, TextPlace};
use crate::entity::Geometry;
use crate::geom::tolerance::{eq_len, wrap_2pi, wrap_signed};
use crate::geom::{fill, Arc, HatchFill, Line, Point2, Polyline, Segment, Vec2};
use crate::text::Text;
use std::f64::consts::TAU;

/// 線・矢印・文字の中心の、許すずれ。文字の高さに対する割合。
///
/// 高さ 2.5 mm の文字で 0.28 mm。印刷した線 1 本の太さで、見分けがつかない（ADR-0085）。CAD の開いた矢印は
/// ymcad より細く、文字と同じ大きさの矢印で、先の広がりが 0.105 倍ずれる（ADR-0090）。
const MAX_OFFSET: f64 = 0.11;

/// ぴったり合うとみなすずれ。文字の高さに対する割合。
const EXACT_OFFSET: f64 = 0.01;

/// 線の間の文字のために寸法線を切った端の、寸法線に沿って許すずれ。いちばん大きいとき。文字の高さに対する割合。
///
/// 切れ目の広さは、そのソフトの字の幅で決まる。ymcad は自分の字の幅で切り直すので、同じにはならない（ADR-0090）。
const MAX_CUT_OFFSET: f64 = 0.5;

/// 文字の向きの、許すずれ \[rad\]。
const MAX_TURN: f64 = 0.01;

/// 文字の高さの、同じとみなす違いの割合。
const SAME_HEIGHT: f64 = 0.01;

/// 絵の部品の数の上限。寸法の絵は、20 個ほど。これより多い絵は、寸法にしない（比べる手間は、数の 2 乗になる）。
const MAX_PARTS: usize = 64;

/// 絵をたどる図形の数の上限。何も無いブロックの入れ子を、たどり続けないように。
const MAX_VISITS: usize = 256;

/// 寸法の絵。
#[derive(Default)]
pub(in crate::dxf::read) struct Picture {
    parts: Vec<Geometry>,
    visits: usize,
}

impl Picture {
    pub(in crate::dxf::read) fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    /// 図形を 1 つ見る。多すぎれば `false`。
    pub(in crate::dxf::read) fn visit(&mut self) -> bool {
        self.visits += 1;
        self.visits <= MAX_VISITS
    }

    /// 図形を足す。寸法の絵に出ない種類か、多すぎれば `false`。
    pub(in crate::dxf::read) fn add(&mut self, geom: Geometry) -> bool {
        let is_known = match &geom {
            Geometry::Line(_) | Geometry::Arc(_) | Geometry::Circle(_) => true,
            Geometry::Text(_) => true,
            Geometry::Polyline(p) => p.vertices.len() <= MAX_PARTS,
            Geometry::Hatch(h) => {
                let vertices: usize = h.loops.iter().map(|l| l.vertices.len()).sum();
                h.fill == HatchFill::Solid && vertices <= MAX_PARTS
            }
            Geometry::Xline(_) | Geometry::Dimension(_) | Geometry::Instance(_) => false,
        };
        self.parts.push(geom);
        is_known && self.parts.len() <= MAX_PARTS
    }

    /// `p` で置いた絵。文字が無いか、1 つの寸法の文字に見えなければ `None`。
    fn placed(&self, p: Placement) -> Option<Shown> {
        let mut strokes = Strokes::default();
        let mut texts = Vec::new();
        for part in &self.parts {
            match place(part, Point2::ORIGIN, p) {
                Geometry::Text(text) => texts.push(text),
                other => strokes.add(other),
            }
        }
        let label = Label::of(&texts)?;
        (strokes.count() <= MAX_PARTS).then_some(Shown {
            strokes,
            label,
            cuts: Vec::new(),
        })
    }
}

/// 画面に出る線と文字。
struct Shown {
    strokes: Strokes,
    label: Label,
    /// 寸法線を文字の所で切った端。ファイルの絵では、空。
    cuts: Vec<Cut>,
}

impl Shown {
    fn of(dim: &Dimension) -> Option<Self> {
        let parts = dim.parts();
        let strokes = Strokes::of(&parts);
        let label = Label::of(std::slice::from_ref(&parts.text))?;
        let cuts = match dim.style.text_place {
            TextPlace::Above => Vec::new(),
            TextPlace::Between | TextPlace::Level => {
                strokes.cuts(&label, dim.style.text_gap * dim.style.scale)
            }
        };
        Some(Self {
            strokes,
            label,
            cuts,
        })
    }

    /// 同じに見えるか。`self` が作った寸法で、`picture` がファイルの絵。
    ///
    /// `offset` は許すずれで、文字の高さに対する割合。
    fn is_like(&self, picture: &Self, offset: f64, is_text_compared: bool) -> bool {
        let max = offset * picture.label.height;
        // 寸法線の上だけで緩める。矢印や補助線の違いを見逃さない。
        let near = |p: Point2| {
            let cuts = self.cuts.iter().filter(move |cut| cut.is_on_line(p, max));
            cuts.map(move |cut| (cut, cut.end.dist(p)))
        };
        // 絵の線が、文字の側へ長い分。
        let longer = |p: Point2| {
            let ends = near(p).filter(|(cut, dist)| *dist <= cut.inward);
            ends.map(|(cut, _)| cut.inward).fold(max, f64::max)
        };
        // 絵の線が、文字から遠くで切れている分。
        let shorter = |p: Point2| {
            let left = near(p).map(|(cut, dist)| cut.outward - dist);
            left.fold(max, f64::max)
        };
        // 塗った矢印と、線だけの矢印を取り違えない。
        self.strokes.fills.is_empty() == picture.strokes.fills.is_empty()
            && (!is_text_compared || self.label.is_like(&picture.label, max))
            && picture.strokes.is_within(&self.strokes, &longer)
            && self.strokes.is_within(&picture.strokes, &shorter)
    }
}

/// 寸法線を文字の所で切った端と、そこで許すずれ。
struct Cut {
    end: Point2,
    line: CutLine,
    /// 文字の側へのずれ。両側から延びても、文字を貫くまでにはならない。
    inward: f64,
    /// 文字から離れる側へのずれ。残った線の、文字から遠い半分は要る。
    outward: f64,
}

enum CutLine {
    Straight(Line),
    Round(Arc),
}

impl Cut {
    /// 切った寸法線か、その続きの上か。
    fn is_on_line(&self, p: Point2, max: f64) -> bool {
        let off = match &self.line {
            CutLine::Straight(line) => p.dist(line.point_at(line.closest_param(p))),
            CutLine::Round(arc) => p.dist(arc.center) - arc.radius,
        };
        off.abs() <= max
    }
}

/// 寸法の文字。
struct Label {
    content: String,
    height: f64,
    rotation: f64,
    /// 字の幅の倍率。
    width_factor: f64,
    /// 倍率を掛けない字の並びの幅の半分。
    half_width: f64,
    /// 最初の行の上端から、最後の行のベースラインまでの半分。
    half_height: f64,
    /// 字の真ん中。最初の行の上端から、最後の行のベースラインまで。
    center: Point2,
}

impl Label {
    /// 高さと向きのそろった文字の並び。行ごとに分けて書いた文字は、上から 1 つにつなぐ。
    fn of(texts: &[Text]) -> Option<Self> {
        let first = texts.first()?;
        let along = Vec2::from_angle(first.rotation);
        let up = along.perp();
        let [mut min, mut max] = [f64::INFINITY, f64::NEG_INFINITY].map(|v| Vec2::new(v, v));
        let mut rows = Vec::new();
        for text in texts {
            let is_like = |a: f64, b: f64| (a / b - 1.0).abs() <= SAME_HEIGHT;
            let is_same = is_like(text.height, first.height)
                && is_like(text.width_factor, first.width_factor)
                && is_same_turn(text.rotation, first.rotation);
            if !is_same {
                return None;
            }
            let mut top = f64::NEG_INFINITY;
            for line in text.layout().lines {
                let end = Vec2::new(line.width, text.height);
                for corner in [line.origin, line.origin + end] {
                    let at = text.to_model(corner) - first.position;
                    let at = Vec2::new(at.dot(along), at.dot(up));
                    min = Vec2::new(min.x.min(at.x), min.y.min(at.y));
                    max = Vec2::new(max.x.max(at.x), max.y.max(at.y));
                    top = top.max(at.y);
                }
            }
            rows.push((top, text.content.as_str()));
        }
        rows.sort_by(|a, b| b.0.total_cmp(&a.0));
        let rows: Vec<&str> = rows.into_iter().map(|(_, content)| content).collect();
        let middle = (min + max) * 0.5;
        Some(Self {
            content: rows.join("\n"),
            height: first.height,
            rotation: first.rotation,
            width_factor: first.width_factor,
            half_width: 0.5 * (max.x - min.x) / first.width_factor,
            half_height: 0.5 * (max.y - min.y),
            center: first.position + along * middle.x + up * middle.y,
        })
    }

    /// 文字を囲む四角を `gap` だけ広げた、縁の上か。
    fn is_at_edge(&self, p: Point2, gap: f64) -> bool {
        let at = (p - self.center).rotated(-self.rotation);
        let x = at.x.abs() - (self.half_width * self.width_factor + gap);
        let y = at.y.abs() - (self.half_height + gap);
        x.max(y).abs() <= EXACT_OFFSET * self.height
    }

    fn is_like(&self, other: &Self, max: f64) -> bool {
        // 記号の字の幅はソフトによって違うので、幅そのものではなく、倍率の違いで動く量を見る。
        let widened = other.half_width * (self.width_factor - other.width_factor).abs();
        self.center.dist(other.center) <= max
            && widened <= max
            && is_same_turn(self.rotation, other.rotation)
    }
}

fn is_same_turn(a: f64, b: f64) -> bool {
    wrap_signed(a - b).abs() <= MAX_TURN
}

/// 同じ字か。直径の記号は、書くソフトによって違う字を使う。
fn is_same_content(a: &str, b: &str) -> bool {
    let plain = |s: &str| {
        let s = s.replace(['Φ', 'ø', 'Ø', '⌀', '∅'], "φ");
        let rows = s.lines().map(str::trim).filter(|row| !row.is_empty());
        rows.collect::<Vec<_>>().join("\n")
    };
    plain(a) == plain(b)
}

/// 線・円弧・塗りの集まり。
#[derive(Default)]
struct Strokes {
    lines: Vec<Line>,
    arcs: Vec<Arc>,
    fills: Vec<Polyline>,
}

impl Strokes {
    fn of(parts: &DimParts) -> Self {
        let ring = |fill: &DimFill| {
            let sagitta = match fill {
                DimFill::Disc(disc) => 0.05 * disc.radius,
                DimFill::Triangle(_) => 1.0,
            };
            Polyline::new(fill.outline(sagitta), true)
        };
        Self {
            lines: parts.lines.clone(),
            arcs: parts.arcs.clone(),
            fills: parts.fills.iter().map(ring).collect(),
        }
    }

    fn add(&mut self, geom: Geometry) {
        match geom {
            Geometry::Line(line) => self.add_line(line),
            Geometry::Arc(arc) => self.arcs.push(arc),
            Geometry::Circle(c) => self.arcs.push(Arc::new(c.center, c.radius, 0.0, TAU)),
            Geometry::Polyline(p) => {
                for segment in p.segments() {
                    match segment {
                        Segment::Line(line) => self.add_line(line),
                        Segment::Arc(arc) => match arc.to_arc() {
                            Some(arc) => self.arcs.push(arc),
                            None => self.add_line(arc.chord()),
                        },
                    }
                }
            }
            Geometry::Hatch(hatch) => self.fills.extend(hatch.loops),
            // [`Picture::add`] が断っている。文字は、別に比べる。
            Geometry::Text(_)
            | Geometry::Xline(_)
            | Geometry::Dimension(_)
            | Geometry::Instance(_) => {}
        }
    }

    fn add_line(&mut self, line: Line) {
        if !line.a.eq_tol(line.b) {
            self.lines.push(line);
        }
    }

    /// 文字を囲む四角の縁で切れている端。
    fn cuts(&self, label: &Label, gap: f64) -> Vec<Cut> {
        let most = MAX_CUT_OFFSET * label.height;
        let cut = |end: Point2, line: CutLine, length: f64| {
            label.is_at_edge(end, gap).then(|| Cut {
                end,
                line,
                inward: most.min(0.5 * end.dist(label.center)),
                outward: most.min(0.5 * length),
            })
        };
        let lines = self.lines.iter().flat_map(|line| {
            let ends = [line.a, line.b].into_iter();
            ends.filter_map(move |end| cut(end, CutLine::Straight(*line), line.length()))
        });
        let arcs = self.arcs.iter().flat_map(|arc| {
            let ends = [arc.start_point(), arc.end_point()].into_iter();
            ends.filter_map(move |end| cut(end, CutLine::Round(*arc), arc.radius * arc.sweep()))
        });
        lines.chain(arcs).collect()
    }

    fn count(&self) -> usize {
        self.lines.len() + self.arcs.len() + self.fills.len()
    }

    /// どれかの線か塗りまでの距離。
    fn dist_to(&self, p: Point2) -> f64 {
        let lines = self.lines.iter().map(|l| l.dist_to(p));
        let arcs = self.arcs.iter().map(|a| a.dist_to(p));
        let fills = self.fills.iter().map(|ring| {
            if fill::is_inside(std::slice::from_ref(ring), p) {
                0.0
            } else {
                ring.dist_to(p)
            }
        });
        lines.chain(arcs).chain(fills).fold(f64::INFINITY, f64::min)
    }

    fn ends(&self) -> Vec<Point2> {
        let lines = self.lines.iter().flat_map(|l| [l.a, l.b]);
        let arcs = self.arcs.iter();
        let arcs = arcs.flat_map(|a| [a.start_point(), a.end_point()]);
        let fills = self.fills.iter().flat_map(Polyline::points);
        lines.chain(arcs).chain(fills).collect()
    }

    /// この線のどこからも、そこでの `max_at` 以内に `other` の線があるか。
    ///
    /// 線の途中が欠けていても気づくように、`other` の端のそばと、その間の真ん中で比べる。
    fn is_within(&self, other: &Self, max_at: &dyn Fn(Point2) -> f64) -> bool {
        let ends = other.ends();
        let is_near = |mut at: Vec<f64>, point: &dyn Fn(f64) -> Point2| {
            at.sort_by(f64::total_cmp);
            let middles: Vec<f64> = at.windows(2).map(|w| f64::midpoint(w[0], w[1])).collect();
            at.into_iter()
                .chain(middles)
                .map(point)
                .all(|p| other.dist_to(p) <= max_at(p))
        };
        let edges = self.fills.iter().flat_map(Polyline::segments);
        let edges = edges.map(|edge| Line::new(edge.start(), edge.end()));
        let mut lines = self.lines.iter().copied().chain(edges);
        let mut arcs = self.arcs.iter();
        lines.all(|line| {
            let at = ends.iter().map(|p| line.closest_param(*p).clamp(0.0, 1.0));
            is_near(at.chain([0.0, 1.0]).collect(), &|t| line.point_at(t))
        }) && arcs.all(|arc| {
            let sweep = arc.sweep();
            let at = |p: &Point2| wrap_2pi((*p - arc.center).angle() - arc.start_angle) / sweep;
            let at = ends.iter().map(at).filter(|t| *t <= 1.0);
            let evenly = (0..=16).map(|i| f64::from(i) / 16.0);
            is_near(at.chain(evenly).collect(), &|t| arc.point_at(t))
        })
    }
}

/// 絵と同じに見える寸法。`scale` は、置かれ方に共通の倍率。
///
/// 書いてある設定がそのまま合うとは限らないので、足りないもの（桁・矢印の形・文字の場所）は、絵から決める。
pub(super) fn fit(
    proposal: &Proposal,
    scale: f64,
    picture: &Picture,
    placements: &[Placement],
) -> Option<Dimension> {
    let main = main_placement(placements, scale);
    let shown = picture.placed(main)?;
    let mut dim = proposal.dim.clone();
    enlarge(&mut dim.style, scale);
    let mut dim = placed(&dim, main)?;
    if !is_drawable(&dim) || !has_same_value(&mut dim, &shown.label.content) {
        return None;
    }

    let others: Vec<(Placement, Shown)> = placements
        .iter()
        .filter(|p| **p != main)
        .map(|p| Some((*p, picture.placed(*p)?)))
        .collect::<Option<_>>()?;
    let accept = |candidate: &Dimension, offset: f64| -> Option<Dimension> {
        if !is_drawable(candidate) || !Shown::of(candidate)?.is_like(&shown, offset, true) {
            return None;
        }
        let mut found = proposal.dim.clone();
        found.style = candidate.style;
        found.text_at = text_at_before(candidate, main);
        let is_like = |(p, shown): &(Placement, Shown)| {
            let here = placed(&found, *p).and_then(|dim| Shown::of(&dim));
            here.is_some_and(|here| here.is_like(shown, offset, !p.flipped))
        };
        others.iter().all(is_like).then_some(found)
    };

    let first = (dim.style.arrow, dim.style.arrow_size);
    let sizes = sizes(&dim, shown.label.height);
    // 文字の位置は、スタイルに書いてあるものを先に試す。
    let mut places = TextPlace::ALL;
    places.sort_by_key(|place| *place != dim.style.text_place);
    let with_place = |text_place| {
        let sizes = sizes.iter();
        sizes.map(move |style| DimStyle {
            text_place,
            ..*style
        })
    };
    let styles: Vec<DimStyle> = places.into_iter().flat_map(with_place).collect();
    // 塗りの有る無しが絵と違う矢印は、作って比べるまでもない。
    let is_filled = |arrow| matches!(arrow, ArrowShape::Filled | ArrowShape::Dot);
    let arrows: Vec<(ArrowShape, f64)> = std::iter::once(first)
        .chain(proposal.arrows.iter().copied())
        .filter(|(arrow, _)| is_filled(*arrow) != shown.strokes.fills.is_empty())
        .collect();
    // ぴったり合うものがあれば、それにする。似た大きさの矢印のうち、先に試したものにならないように。
    for offset in [EXACT_OFFSET, MAX_OFFSET] {
        // 決まりどおりの場所で合うなら、文字を動かしたことにしない。
        for is_moved in [false, true] {
            if proposal.is_moved && !is_moved {
                continue;
            }
            let candidates = arrows
                .iter()
                .flat_map(|arrow| styles.iter().map(move |style| (*arrow, style)));
            for ((arrow, arrow_size), style) in candidates {
                dim.style = DimStyle {
                    arrow,
                    arrow_size,
                    ..*style
                };
                dim.text_at = None;
                let found = if is_moved {
                    moved_to(&dim, shown.label.center).and_then(|dim| accept(&dim, offset))
                } else {
                    accept(&dim, offset)
                };
                if found.is_some() {
                    return found;
                }
            }
        }
    }
    None
}

/// 文字の場所を決める置かれ方。`scale` は、置かれ方に共通の倍率。
///
/// 反転して置いた字は、ほかの CAD では裏返しになり、比べられない。反転していない置かれ方で決める。
pub(super) fn main_placement(placements: &[Placement], scale: f64) -> Placement {
    let upright = placements.iter().find(|p| !p.flipped).copied();
    upright.unwrap_or(Placement {
        scale,
        ..Placement::at(Point2::ORIGIN)
    })
}

/// `main` で置いたとき、文字の真ん中が `center`（置く前の座標）の所に来る寸法。
pub(super) fn with_center(
    mut dim: Dimension,
    center: Point2,
    main: Placement,
) -> Option<Dimension> {
    // 文字の大きさは置いても変わらないので、真ん中は、置いた所で合わせる。
    dim.text_at = Some(center);
    let here = placed(&dim, main)?;
    dim.text_at = text_at_before(&moved_to(&here, here.text_at?)?, main);
    Some(dim)
}

/// `main` で置いた寸法 `dim` の `text_at` の、置く前の座標。
fn text_at_before(dim: &Dimension, main: Placement) -> Option<Point2> {
    let dim = Geometry::Dimension(Box::new(dim.clone()));
    match unplace(&dim, Point2::ORIGIN, main) {
        Geometry::Dimension(back) => back.text_at,
        _ => None,
    }
}

/// 文字の高さが絵と同じ見た目。違えば、文字だけを変えたものと、全体の尺度を変えたもの。
fn sizes(dim: &Dimension, height: f64) -> Vec<DimStyle> {
    let style = dim.style;
    let ratio = height / (style.text_height * style.scale);
    if (ratio - 1.0).abs() <= SAME_HEIGHT {
        return vec![style];
    }
    let [text_height, scale] = [style.text_height, style.scale].map(|v| tidy(v * ratio));
    vec![
        DimStyle {
            text_height,
            ..style
        },
        DimStyle { scale, ..style },
    ]
}

fn placed(dim: &Dimension, p: Placement) -> Option<Dimension> {
    match place(
        &Geometry::Dimension(Box::new(dim.clone())),
        Point2::ORIGIN,
        p,
    ) {
        Geometry::Dimension(dim) => Some(*dim),
        _ => None,
    }
}

/// 出す字が `content` と同じになるように、桁を決める。どう書いても同じにならなければ `false`。
fn has_same_value(dim: &mut Dimension, content: &str) -> bool {
    // 末尾の 0 を消すかは、書いていないファイルが多い。
    for _ in 0..2 {
        if is_same_content(&dim.label(), content) {
            return true;
        }
        dim.style.trim_zeros = !dim.style.trim_zeros;
    }
    let after_point = content.match_indices('.').map(|(i, _)| {
        let digits = content[i + 1..].bytes().take_while(u8::is_ascii_digit);
        u8::try_from(digits.count()).unwrap_or(u8::MAX)
    });
    let max = DimStyle::MAX_DECIMALS;
    let after_point: Vec<u8> = after_point.filter(|n| *n <= max).take(8).collect();
    for decimals in after_point.into_iter().chain([0]) {
        for thousands in [false, true] {
            dim.style.decimals = decimals;
            dim.style.angle_decimals = decimals;
            dim.style.trim_zeros = false;
            dim.style.thousands = thousands;
            if is_same_content(&dim.label(), content) {
                return true;
            }
        }
    }
    false
}

/// 文字の真ん中を `center` へ動かした寸法。
fn moved_to(dim: &Dimension, center: Point2) -> Option<Dimension> {
    /// 引き出し線の向きが変わると、文字の場所も変わる。2、3 回で決まる。
    const TRIES: usize = 5;
    let mut dim = dim.clone();
    let mut at = center;
    for _ in 0..TRIES {
        dim.text_at = Some(at);
        let left = center - Label::of(std::slice::from_ref(&dim.parts().text))?.center;
        if eq_len(left.len(), 0.0) {
            break;
        }
        at += left;
    }
    dim.text_at = Some(at);
    Some(dim)
}
