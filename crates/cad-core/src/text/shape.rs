//! 図形としての文字。

use super::{font, Layout};
use crate::error::{CadError, Result};
use crate::geom::tolerance::{eq_angle, is_zero_len, wrap_signed};
use crate::geom::{Aabb, Line, Point2, Vec2};
use std::f64::consts::{FRAC_PI_2, PI};

/// 図面の文字。1 行でも、何行でもよい。
///
/// 字の形は [`font`] の線フォントで決まり、太さは持たない。
#[derive(Clone, Debug, PartialEq)]
pub struct Text {
    /// 揃えの基準点。ここを中心に回り、`align` の決める側に文字が並ぶ。
    pub position: Point2,
    /// 大文字の高さ。正。
    pub height: f64,
    /// 行の向き \[rad\]。
    pub rotation: f64,
    /// 基準点に対する揃え。
    pub align: TextAlign,
    /// 字の幅の倍率。正。1 がフォントのまま。
    pub width_factor: f64,
    /// 行送りの倍率。正。1 が、高さの [`Text::LINE_PITCH`] 倍。
    pub line_spacing: f64,
    /// 折り返しの幅。正。`None` なら折り返さない。
    pub wrap_width: Option<f64>,
    /// 中身。改行は `\n`。ほかの制御文字は入れない。
    pub content: String,
}

/// 横と縦の揃え。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextAlign {
    /// 横。行ごとに揃える。
    pub h: HAlign,
    /// 縦。
    pub v: VAlign,
}

/// 横の揃え。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HAlign {
    /// 基準点が行の左端。
    #[default]
    Left,
    /// 基準点が行の真ん中。
    Center,
    /// 基準点が行の右端。
    Right,
}

/// 縦の揃え。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VAlign {
    /// 基準点が、最初の行の大文字の上端。
    Top,
    /// 基準点が、`Top` と `Baseline` の真ん中。
    Middle,
    /// 基準点が、最後の行のベースライン。
    #[default]
    Baseline,
}

impl TextAlign {
    /// 揃えを作る。
    #[must_use]
    pub fn new(h: HAlign, v: VAlign) -> Self {
        Self { h, v }
    }

    /// 文字を 180 度回しても、同じ場所を占める揃え。
    fn turned(self) -> Self {
        let v = match self.v {
            VAlign::Top => VAlign::Baseline,
            VAlign::Middle => VAlign::Middle,
            VAlign::Baseline => VAlign::Top,
        };
        Self {
            h: self.h.swapped(),
            v,
        }
    }
}

impl HAlign {
    /// 左右を入れ替えた揃え。
    pub(crate) fn swapped(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Center => Self::Center,
            Self::Right => Self::Left,
        }
    }
}

/// 文字の座標系での四角。
#[derive(Clone, Copy, Debug)]
struct Extent {
    min: Point2,
    max: Point2,
}

impl Extent {
    fn corners(self) -> [Point2; 4] {
        let (min, max) = (self.min, self.max);
        [
            min,
            Point2::new(max.x, min.y),
            max,
            Point2::new(min.x, max.y),
        ]
    }

    /// 四角の外なら、四角までの距離。中なら 0。
    fn dist_to(self, p: Point2) -> f64 {
        let beyond = |v: f64, lo: f64, hi: f64| (lo - v).max(v - hi).max(0.0);
        Vec2::new(
            beyond(p.x, self.min.x, self.max.x),
            beyond(p.y, self.min.y, self.max.y),
        )
        .len()
    }
}

/// 大文字の高さがこれより小さい文字は、字の代わりに行ごとの線 1 本で描く [px]。
///
/// これより小さいと、漢字はつぶれて読めない。図面全体を表示すると、読めない字の線が何百万本にもなる。
const READABLE_PX: f64 = 4.0;
/// 大文字の高さがこれより小さい文字は、点を間引いた字形（[`font::coarse_glyph`]）で描く [px]。
///
/// 漢字は 1 文字に 50 点ほどあり、小さく見えるときは、ほとんどが同じ画素に重なる。
const COARSE_PX: f64 = 12.0;

impl Text {
    /// 行送り。`line_spacing` が 1 のときの、高さに対する倍率。
    pub const LINE_PITCH: f64 = 5.0 / 3.0;

    /// 中身の字数の上限。改行も数える。
    ///
    /// 仕様書を丸ごと貼っても足りる長さ。字ごとに線が何十本もあるので、上限が無いと、1 つの文字だけで
    /// 図面が開けないほど重くなる。
    pub const MAX_CHARS: usize = 100_000;

    /// 枠の上下の余白。高さに対する倍率。漢字とかなは、ちょうどこの中に収まる。
    ///
    /// 上下で同じ幅にしておくと、180 度回しても枠が同じ場所に来る（[`Self::upright`]）。
    const MARGIN: f64 = 0.2;

    /// 左揃え・ベースライン基準の、回っていない文字。
    #[must_use]
    pub fn new(position: Point2, height: f64, content: impl Into<String>) -> Self {
        Self {
            position,
            height,
            rotation: 0.0,
            align: TextAlign::default(),
            width_factor: 1.0,
            line_spacing: 1.0,
            wrap_width: None,
            content: content.into(),
        }
    }

    /// 図形として成り立つか。
    ///
    /// # Errors
    ///
    /// 数が有限でない・高さや倍率や折り返しの幅が正でない・大きすぎて範囲を表せない・見える文字が
    /// 1 つも無い（選べず、消せなくなる）・改行のほかの制御文字がある・中身が [`Self::MAX_CHARS`] より
    /// 長い場合。
    pub fn validate(&self) -> Result<()> {
        use CadError::DegenerateGeometry;
        let is_positive = |v: f64| v.is_finite() && v > 0.0;
        if !self.position.x.is_finite() || !self.position.y.is_finite() {
            return Err(DegenerateGeometry("文字の位置が有限ではありません"));
        }
        if !self.rotation.is_finite() {
            return Err(DegenerateGeometry("文字の角度が有限ではありません"));
        }
        if !is_positive(self.height) || is_zero_len(self.height) {
            return Err(DegenerateGeometry(
                "文字の高さは 0 より大きい有限の値でなければなりません",
            ));
        }
        if !is_positive(self.width_factor) || !is_positive(self.line_spacing) {
            return Err(DegenerateGeometry(
                "文字の幅と行送りの倍率は 0 より大きい有限の値でなければなりません",
            ));
        }
        if !self.wrap_width.is_none_or(is_positive) {
            return Err(DegenerateGeometry(
                "文字の折り返しの幅は 0 より大きい有限の値でなければなりません",
            ));
        }
        if self.content.chars().nth(Self::MAX_CHARS).is_some() {
            return Err(DegenerateGeometry("文字の中身が長すぎます（10 万字まで）"));
        }
        if self.content.chars().any(|c| c != '\n' && c.is_control()) {
            return Err(DegenerateGeometry("文字に使えない制御文字が入っています"));
        }
        if !has_visible(&self.content) {
            return Err(DegenerateGeometry(
                "文字の中身がありません（空白だけの文字は、見えず、選べなくなります）",
            ));
        }
        if !self.has_finite_extent() {
            return Err(DegenerateGeometry("文字が大きすぎます"));
        }
        Ok(())
    }

    /// 範囲を表せる大きさか。
    ///
    /// 字の線は、どれも枠から 1 字の大きさより遠くへは出ない。1 本ずつたどると、1 万字を打つ間、1 打ごとに
    /// 重くなる。
    fn has_finite_extent(&self) -> bool {
        let mut extent = self.local_frame(&self.layout());
        let glyph = Vec2::new(self.height * self.width_factor, self.height);
        extent.min = extent.min - glyph;
        extent.max = extent.max + glyph;
        let corners = extent.corners().map(|p| self.to_model(p));
        corners.iter().all(|p| p.x.is_finite() && p.y.is_finite())
    }

    /// 行の間隔（ベースラインからベースラインまで）。
    #[must_use]
    pub fn line_pitch(&self) -> f64 {
        self.height * Self::LINE_PITCH * self.line_spacing
    }

    /// 行に分けて、行ごとの位置を決める。
    #[must_use]
    pub fn layout(&self) -> Layout<'_> {
        Layout::of(self)
    }

    /// 文字の座標系（[`Layout`] の座標）の点を、図面の座標へ移す。
    #[must_use]
    pub fn to_model(&self, local: Point2) -> Point2 {
        let along = Vec2::from_angle(self.rotation);
        self.position + along * local.x + along.perp() * local.y
    }

    /// 図面の座標の点を、文字の座標系へ移す。[`Self::to_model`] の逆。
    fn to_local(&self, p: Point2) -> Point2 {
        let along = Vec2::from_angle(self.rotation);
        let v = p - self.position;
        Point2::new(v.dot(along), v.dot(along.perp()))
    }

    /// 字の線を順に `f` へ渡す（図面の座標の折れ線。どれも 2 点以上）。
    ///
    /// `points` は点を並べる入れ物。続けて呼ぶときに同じものを渡すと、確保が 1 回で済む。
    pub fn for_each_stroke(&self, points: &mut Vec<Point2>, f: impl FnMut(&[Point2])) {
        self.strokes_with(font::glyph, points, f);
    }

    /// [`Self::for_each_stroke`] を、`find` で引いた字形で行う。
    fn strokes_with(
        &self,
        find: fn(char) -> font::Glyph,
        points: &mut Vec<Point2>,
        mut f: impl FnMut(&[Point2]),
    ) {
        // `to_model` と同じ計算。向きを 1 点ずつ求め直さないように、ここで 1 回だけ求める。
        let along = Vec2::from_angle(self.rotation);
        let up = along.perp();
        self.for_each_glyph(&self.layout(), find, |pen, glyph| {
            for stroke in glyph.strokes() {
                points.clear();
                points.extend(stroke.points().map(|p| {
                    let p = self.scaled_from(pen, p);
                    self.position + along * p.x + up * p.y
                }));
                f(points);
            }
        });
    }

    /// 1 画素が図面の長さ `px` のとき、字の形が読めるか。
    #[must_use]
    pub fn is_readable_at(&self, px: f64) -> bool {
        self.height >= READABLE_PX * px
    }

    /// 1 画素が図面の長さ `px` の画面に描く線を、順に `f` へ渡す。
    ///
    /// 読める大きさなら字の線（小さい字では、見た目の変わらない点を省く）。読めない大きさなら、行ごとに、大文字の高さの
    /// 真ん中を通る線を 1 本。
    pub fn for_each_visible_stroke(&self, px: f64, mut f: impl FnMut(&[Point2])) {
        if self.is_readable_at(px) {
            let find = if self.height < COARSE_PX * px {
                font::coarse_glyph
            } else {
                font::glyph
            };
            self.strokes_with(find, &mut Vec::new(), f);
            return;
        }
        let middle = Vec2::new(0.0, 0.5 * self.height);
        for line in self.layout().lines.iter().filter(|line| line.width > 0.0) {
            let from = line.origin + middle;
            let to = from + Vec2::new(line.width, 0.0);
            f(&[self.to_model(from), self.to_model(to)]);
        }
    }

    /// 字を順に、置く場所（文字の座標系での、ベースラインの左端）と一緒に `f` へ渡す。
    fn for_each_glyph(
        &self,
        layout: &Layout<'_>,
        find: fn(char) -> font::Glyph,
        mut f: impl FnMut(Point2, font::Glyph),
    ) {
        for line in &layout.lines {
            let mut pen = line.origin;
            for c in line.text.chars() {
                let glyph = find(c);
                f(pen, glyph);
                pen.x += glyph.advance() * self.height * self.width_factor;
            }
        }
    }

    /// `pen` に置いた字の、フォントの座標の点 `p` の場所（文字の座標系）。
    fn scaled_from(&self, pen: Point2, p: Point2) -> Point2 {
        Point2::new(
            pen.x + p.x * self.height * self.width_factor,
            pen.y + p.y * self.height,
        )
    }

    /// 字の線を全部集めたもの（図面の座標の折れ線）。
    #[must_use]
    pub fn strokes(&self) -> Vec<Vec<Point2>> {
        let mut out = Vec::new();
        self.for_each_stroke(&mut Vec::new(), |stroke| out.push(stroke.to_vec()));
        out
    }

    /// 文字が占める場所（図面の座標の、傾いた四角）。左下・右下・右上・左上の順（文字を読む向きで）。
    ///
    /// 横はいちばん長い行の字送りの幅、縦は大文字の上端とベースラインに [`Self::MARGIN`] を足したもの。
    /// 「g」の下端や、上に記号の付いた大文字は、わずかにはみ出す。
    #[must_use]
    pub fn frame(&self) -> [Point2; 4] {
        self.local_frame(&self.layout())
            .corners()
            .map(|p| self.to_model(p))
    }

    fn local_frame(&self, layout: &Layout<'_>) -> Extent {
        let margin = self.height * Self::MARGIN;
        let lines = &layout.lines;
        let left = lines.iter().map(|l| l.origin.x);
        let right = lines.iter().map(|l| l.origin.x + l.width);
        let (first, last) = (lines[0].origin.y, lines[lines.len() - 1].origin.y);
        Extent {
            min: Point2::new(left.fold(f64::INFINITY, f64::min), last - margin),
            max: Point2::new(
                right.fold(f64::NEG_INFINITY, f64::max),
                first + self.height + margin,
            ),
        }
    }

    /// 境界ボックス。枠（[`Self::frame`]）と、そこからはみ出す線を全部含む。
    ///
    /// 線だけの範囲にはしない。枠の中を押しても拾えるので（[`Self::dist_to`]）、範囲で候補を絞ってから
    /// 距離を測る所で、拾えるはずの文字が漏れる。
    #[must_use]
    pub fn bbox(&self) -> Aabb {
        let layout = self.layout();
        let mut extent = self.local_frame(&layout);
        self.for_each_glyph(&layout, font::glyph, |pen, glyph| {
            for p in glyph.strokes().flat_map(|s| s.points()) {
                let p = self.scaled_from(pen, p);
                extent.min = Point2::new(extent.min.x.min(p.x), extent.min.y.min(p.y));
                extent.max = Point2::new(extent.max.x.max(p.x), extent.max.y.max(p.y));
            }
        });
        Aabb::from_points(extent.corners().map(|p| self.to_model(p)))
    }

    /// 点との距離。
    ///
    /// 字の線までの距離と、「枠までの距離（中なら 0）+ 高さの 4 分の 1」の小さいほう。小さく見える
    /// 文字は枠の中のどこを押しても拾え、大きく見える文字の余白では後ろの線が拾える。
    #[must_use]
    pub fn dist_to(&self, p: Point2) -> f64 {
        let layout = self.layout();
        let p = self.to_local(p);
        let mut best = self.local_frame(&layout).dist_to(p) + 0.25 * self.height;
        self.for_each_glyph(&layout, font::glyph, |pen, glyph| {
            for stroke in glyph.strokes() {
                let mut points = stroke.points().map(|p| self.scaled_from(pen, p));
                let Some(mut from) = points.next() else {
                    continue;
                };
                for to in points {
                    best = best.min(Line::new(from, to).dist_to(p));
                    from = to;
                }
            }
        });
        best
    }

    /// 平行移動した文字。
    #[must_use]
    pub fn translated(&self, v: Vec2) -> Self {
        self.moved_to(self.position + v)
    }

    fn moved_to(&self, position: Point2) -> Self {
        Self {
            position,
            ..self.clone()
        }
    }

    /// `center` を中心に `angle` \[rad\] だけ回した文字。
    #[must_use]
    pub fn rotated(&self, center: Point2, angle: f64) -> Self {
        let mut out = self.moved_to(center + (self.position - center).rotated(angle));
        out.rotation = wrap_signed(self.rotation + angle);
        out
    }

    /// `center` を中心に `factor` 倍（0 でない有限の値）にした文字。
    ///
    /// 負の倍率は 180 度の回転になる（字は裏返らない）。折り返しの幅も倍にするので、行の分かれ方は変わらない。
    #[must_use]
    pub fn scaled(&self, center: Point2, factor: f64) -> Self {
        let mut out = self.moved_to(center + (self.position - center) * factor);
        out.height *= factor.abs();
        out.wrap_width = self.wrap_width.map(|w| w * factor.abs());
        if factor < 0.0 {
            out.rotation = wrap_signed(self.rotation + PI);
        }
        out
    }

    /// `axis` の鏡像。**字は裏返さず**、枠だけが正確に鏡像の位置へ来る。2 回すると元に戻る。
    ///
    /// 字の上は鏡像の上のまま（だから上下逆さまに読める向きにもなる。読みやすくするのは
    /// [`Self::upright`]）。行の向きは逆になるので、横の揃えを左右入れ替えて同じ場所に収める。
    /// `axis` の長さが 0 なら元のまま。
    #[must_use]
    pub fn mirrored(&self, axis: &Line) -> Self {
        let Some(dir) = axis.dir() else {
            return self.clone();
        };
        let foot = axis.point_at(axis.closest_param(self.position));
        let mut out = self.moved_to(foot + (foot - self.position));
        // 軸の向きを φ とすると、向き θ の行の鏡像は 2φ − θ を向く。字の上は、それを時計回りに
        // 90 度回した向き。字を裏返さずに上を合わせると、行は反対の 2φ − θ + π を向く。
        out.rotation = wrap_signed(2.0 * dir.angle() - self.rotation + PI);
        out.align.h = self.align.h.swapped();
        out
    }

    /// そのまま読める向きか（−90° より大きく 90° 以下）。下から上へ読む縦の文字は読める向き。
    #[must_use]
    pub fn is_upright(&self) -> bool {
        is_readable(self.rotation)
    }

    /// 上下逆さまに読める向きなら、同じ場所のまま 180 度回して読める向きにする。
    ///
    /// 単一行なら字も同じ場所。何行もあるときは枠が同じ場所で、行の順は読む向きに合わせて入れ替わる。
    #[must_use]
    pub fn upright(&self) -> Self {
        if self.is_upright() {
            self.clone()
        } else {
            self.turned()
        }
    }

    /// 同じ場所のまま 180 度回した文字。2 回すると元に戻る。
    pub(crate) fn turned(&self) -> Self {
        let mut out = self.clone();
        out.rotation = wrap_signed(self.rotation + PI);
        out.align = self.align.turned();
        out
    }
}

/// 向き `angle` \[rad\] の行が、そのまま読めるか（−90° より大きく 90° 以下）。
fn is_readable(angle: f64) -> bool {
    let a = wrap_signed(angle);
    eq_angle(a, FRAC_PI_2) || (a.abs() < FRAC_PI_2 && !eq_angle(a, -FRAC_PI_2))
}

/// `angle` \[rad\] に沿った行を、読める向き（−90° より大きく 90° 以下）にしたもの。
pub(crate) fn readable_angle(angle: f64) -> f64 {
    wrap_signed(if is_readable(angle) {
        angle
    } else {
        angle + PI
    })
}

/// 見える（線のある）文字が 1 つでもあるか。フォントに無い文字は四角が出るので、見える。
fn has_visible(content: &str) -> bool {
    content
        .chars()
        .any(|c| font::glyph(c).strokes().next().is_some())
}

#[cfg(test)]
mod tests;
