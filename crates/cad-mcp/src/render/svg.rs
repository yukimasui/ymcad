//! 図面を SVG の文字列にする（自前。依存ゼロ）。
//!
//! # 約束
//!
//! - 座標は [`Fit`] を通して画像 px にしてから書く（Y の反転もそこ）。SVG の座標系は画像の px そのもの
//!   （`viewBox="0 0 幅 高さ"`）なので、PNG にするときも拡大縮小しない
//! - 非表示のレイヤは描かない。表示範囲に入らない図形は書かない（件数は [`Stats`] に残す）
//! - 色は ACI。背景に沈む色だけを、読める明るさへ寄せる（`AciColor::rgb_on`。アプリの描画と同じ）
//! - 破線は線種の `dash_pattern_px`（画像 px で与えられる）をそのまま `stroke-dasharray` にする
//! - 文字は、線フォントの線を `<path>` で書く（`<text>` にしない。見る側のフォントで形が変わるため）
//! - 無限に伸びる作図線と、表示範囲を横切る線分・ポリラインは、表示範囲で切ってから書く
//!   （巨大な座標をラスタライザへ渡さないため。アプリの描画と同じ）
//! - インスタンスは、見えている中身に展開し、**中身ごとの色・線種**で描く。どれが見えて何色かは
//!   `component::shown_parts` が決める（アプリの描画と同じ。ADR-0077）
//! - 塗りは、図面のどこにあってもほかの図形より先に書く（下に敷く）。濃さと、模様の線を薄い塗りに
//!   変える細かさも、アプリの描画と同じ（ADR-0062）
//! - 円・円弧とポリラインの円弧の区間は `<circle>` / `A` コマンドで書く。ただし半径が
//!   [`MAX_NATIVE_ARC_RADIUS_PX`] を超えるとき（拡大して大きな円の一部だけを見るときと、ほとんど
//!   平らな円弧の区間）は折れ線にして切る。半径が桁違いに大きい円弧をラスタライザの精度に任せると、
//!   見えている部分が数 px ずれる
//! - 出力の大きさの上限は [`draw`] の引数 `max_bytes`。**書きながら見て**、超えた時点で打ち切る
//!   （頂点が数百万のポリライン 1 本でも、上限を大きく超えるぶんは書かない）
//! - 円・円弧とポリラインの円弧の区間は、表示範囲が弧の内側に丸ごと入って線が 1 本も見えないときは書かず、
//!   「描いた」にも数えない

use std::f64::consts::{PI, TAU};
use std::fmt::Write as _;

use cad_core::component::{self, Look};
use cad_core::dimension::{DimFill, Dimension};
use cad_core::geom::intersect::line_arc_segment;
use cad_core::geom::tolerance::{eq_angle, wrap_2pi, wrap_signed};
use cad_core::geom::{
    Aabb, Arc, ArcSegment, Circle, Hatch, HatchFill, Line, Point2, Segment, Vec2,
};
use cad_core::{AciColor, Document, Geometry, Text};

use super::fit::Fit;
use crate::ids::format_id;

/// 線幅 [px]。
const STROKE_PX: f64 = 1.5;

/// 折れ線で近似するときの許容誤差 [px]（アプリの描画と同じ）。
const TESSELLATION_SAGITTA_PX: f64 = 0.1;

/// 模様の繰り返しがこれより細かいときは、線にしない [px]。
const MIN_PATTERN_PX: f64 = 3.0;
/// 模様の線の幅 [px]。
const PATTERN_STROKE_PX: f64 = 1.0;
/// 模様の点の直径 [px]。
const DOT_PX: f64 = 2.0;

/// これより半径が大きい円・円弧は、`<circle>` / `A` ではなく折れ線にする [px]。
pub const MAX_NATIVE_ARC_RADIUS_PX: f64 = 1.0e5;

/// 円弧を、これより大きくない中心角に分けて `A` にする [rad]（120 度）。
///
/// `A` は半径と両端だけを書き、中心は読む側が `√(半径² − (弦長/2)²)` で求める。半円に近いと差がほとんど
/// 0 になり、半径と端点を小数 3 桁に丸めた誤差が平方根で膨らむ（半径 100 px で 0.3 px ずれる）。
/// 分ければ誤差は丸めと同じ大きさのままで、どちら回りの弧かの取り違え（large-arc-flag）も起きない。
const MAX_SWEEP_PER_COMMAND: f64 = 2.0 * PI / 3.0;

/// 巨大な円弧の角度の窓を広げる割合（窓の両端に、窓の幅のこの割合ずつ）。
const WINDOW_PAD_RATIO: f64 = 0.05;

/// 背景。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Background {
    /// アプリと同じ暗い背景（egui の `extreme_bg_color` = 灰 10）。
    Dark,
    /// 白い背景。
    Light,
}

impl Background {
    /// 名前（道具の引数 `background`）から。
    ///
    /// # Errors
    ///
    /// `dark` / `light` でないとき。
    pub fn parse(name: &str) -> Result<Self, String> {
        match name {
            "dark" => Ok(Self::Dark),
            "light" => Ok(Self::Light),
            other => Err(format!("background {other} は使えません（dark / light）")),
        }
    }

    /// 道具の引数に使う名前。
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }

    /// 背景の色。
    fn rgb(self) -> (u8, u8, u8) {
        match self {
            Self::Dark => (10, 10, 10),
            Self::Light => (255, 255, 255),
        }
    }

    /// 図形の色。
    fn stroke(self, color: AciColor) -> String {
        hex(color.rgb_on(self.rgb()))
    }
}

/// `#rrggbb`。
fn hex((r, g, b): (u8, u8, u8)) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// 描いたもの・描かなかったものの数（図面の図形 = トップレベルの図形の単位）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    /// 描いた図形の数。
    pub drawn: usize,
    /// 表示範囲に入らなくて描かなかった図形の数。
    pub outside_view: usize,
    /// 非表示のレイヤにあって描かなかった図形の数。中身が全部隠れているインスタンスも数える。
    pub hidden: usize,
}

/// 図面を描く SVG と、描いた数。
///
/// `tag` は図面の印（各要素に `data-id`（図形 ID）を付けるため）。
///
/// `max_bytes` は SVG の文字列の大きさの上限。書きながら見て、超えたら打ち切って拒む。
///
/// # Errors
///
/// 出力が `max_bytes` を超えたとき（範囲を絞らせる）。
pub fn draw(
    doc: &Document,
    tag: crate::ids::DrawingTag,
    fit: &Fit,
    background: Background,
    max_bytes: usize,
) -> Result<(String, Stats), String> {
    let mut out = String::new();
    let stats = write_svg(&mut out, doc, tag, fit, background, max_bytes)?;
    Ok((out, stats))
}

/// [`draw`] の本体。`out` に書く（失敗したときは書きかけが残る。テストが打ち切りの位置を見る）。
fn write_svg(
    out: &mut String,
    doc: &Document,
    tag: crate::ids::DrawingTag,
    fit: &Fit,
    background: Background,
    max_bytes: usize,
) -> Result<Stats, String> {
    let (w, h) = (fit.width(), fit.height());
    // 書式文字列への書き込みは String に対しては失敗しない。
    let _ = write!(
        out,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\">\n\
<rect width=\"{w}\" height=\"{h}\" fill=\"{}\"/>\n\
<g fill=\"none\" stroke-width=\"{STROKE_PX}\" stroke-linejoin=\"round\">\n",
        hex(background.rgb())
    );

    let (defs, layers, limit) = (doc.definitions(), doc.layers(), doc.frame_limit());
    // 線幅ぶんだけ広げて切る・省く（境界上の図形が消えないように）。
    let cull = fit.view().expanded(fit.px_to_len(STROKE_PX));
    let mut stats = Stats::default();
    let mut fills = String::new();
    let fills_at = out.len();
    for (id, entity) in doc.entities().iter() {
        let before = out.len() + fills.len();
        for part in component::shown_parts(entity, defs, layers, &limit) {
            if !cull.intersects(&part.geom.bbox(defs)) {
                continue;
            }
            let (to, others) = if matches!(*part.geom, Geometry::Hatch(_)) {
                (&mut fills, out.len())
            } else {
                (&mut *out, fills.len())
            };
            let mut ctx = Ctx {
                out: to,
                fit,
                cull,
                style: &Style::of(&part.geom, part.look, background),
                data_id: format_id(tag, id),
                max_bytes: max_bytes.saturating_sub(others),
            };
            ctx.geometry(&part.geom);
            if ctx.is_full() {
                return Err(too_large(max_bytes));
            }
        }
        // 作図線やポリラインは、範囲の中に何も書かないことがある。書いたものだけを「描いた」と数える。
        if out.len() + fills.len() > before {
            stats.drawn += 1;
        } else if component::is_hidden(entity, defs, layers) {
            stats.hidden += 1;
        } else {
            stats.outside_view += 1;
        }
    }
    out.insert_str(fills_at, &fills);
    out.push_str("</g>\n</svg>\n");
    // 終わりのタグを足したぶんも含めて、上限を守る（ちょうど上限の大きさは通す）。
    if out.len() > max_bytes {
        return Err(too_large(max_bytes));
    }
    Ok(stats)
}

/// 上限を超えたときの説明。SVG の大きさは画像の大きさにほとんど依らない（桁が数文字変わるだけ）ので、
/// 促すのは `region` で絞ることだけ。
fn too_large(max_bytes: usize) -> String {
    format!(
        "SVG が上限 {} を超えました。region で範囲を絞ってください（図形の数が多すぎます）",
        crate::render::format_bytes(max_bytes)
    )
}

/// 図形の見た目。
struct Style {
    color: String,
    dashes: &'static [f64],
}

impl Style {
    fn of(geom: &Geometry, look: Look, background: Background) -> Self {
        // 字の細かい線を破線にすると読めないので、文字はいつも実線。
        let dashes = match geom {
            // 寸法線も実線で描くもの（画面と同じ）。塗りの模様は、自分の破線を持つ。
            Geometry::Text(_) | Geometry::Dimension(_) | Geometry::Hatch(_) => &[],
            _ => look.linetype.dash_pattern_px(),
        };
        Self {
            color: background.stroke(look.color),
            dashes,
        }
    }

    /// 要素の属性（先頭に空白つき）。
    fn attrs(&self, data_id: &str) -> String {
        let mut s = format!(" stroke=\"{}\"", self.color);
        if !self.dashes.is_empty() {
            let list: Vec<String> = self.dashes.iter().map(|d| num(*d)).collect();
            let _ = write!(s, " stroke-dasharray=\"{}\"", list.join(" "));
        }
        let _ = write!(s, " data-id=\"{data_id}\"");
        s
    }
}

const PATH_START: &str = "<path d=\"";

/// 1 つの図形を書くための持ち物。
struct Ctx<'a> {
    out: &'a mut String,
    fit: &'a Fit,
    /// 表示範囲を線幅ぶん広げたもの（モデル座標）。
    cull: Aabb,
    style: &'a Style,
    data_id: String,
    /// `out` の大きさの上限。
    max_bytes: usize,
}

impl Ctx<'_> {
    fn geometry(&mut self, g: &Geometry) {
        match g {
            Geometry::Line(l) => {
                if let Some(seg) = l.clip_to(self.cull) {
                    self.line(&seg);
                }
            }
            Geometry::Circle(c) => self.circle(c),
            Geometry::Arc(a) => self.arc(a),
            Geometry::Xline(x) => {
                if let Some(seg) = x.clip_to(self.cull) {
                    self.line(&seg);
                }
            }
            Geometry::Polyline(p) => self.path(p.segments(), p.closed),
            Geometry::Text(t) => self.text(t),
            Geometry::Dimension(d) => self.dimension(d),
            Geometry::Hatch(h) => self.hatch(h),
            Geometry::Instance(_) => {
                unreachable!("write_svg が、見えている中身へ展開してから渡す")
            }
        }
    }

    /// 文字。1 つの図形の線を、全部 1 つの `<path>` にまとめる。画面と同じく、読めない大きさなら行ごとの線。
    fn text(&mut self, t: &Text) {
        let start = self.begin_path();
        let mut pen = None;
        t.for_each_visible_stroke(self.fit.px_to_len(1.0), |points| {
            for w in points.windows(2) {
                if self.is_full() {
                    return;
                }
                self.line_to(&Line::new(w[0], w[1]), &mut pen);
            }
        });
        self.end_path(start, false);
    }

    /// 寸法。画面と同じ展開（[`Dimension::parts`]）を、線・円弧・塗り・文字として書く。
    fn dimension(&mut self, d: &Dimension) {
        let parts = d.parts();
        for l in &parts.lines {
            if let Some(seg) = l.clip_to(self.cull) {
                self.line(&seg);
            }
        }
        for a in &parts.arcs {
            self.arc(a);
        }
        for fill in &parts.fills {
            self.fill(fill);
        }
        self.text(&parts.text);
    }

    /// 塗り。塗りつぶしと細かすぎる模様は面、それ以外の模様は線と点。
    fn hatch(&mut self, h: &Hatch) {
        let percent = h.face_percent(self.fit.px_to_len(PATTERN_STROKE_PX));
        let opacity = f64::from(percent) / 100.0;
        if h.fill == HatchFill::Solid {
            return self.region(h, opacity);
        }
        let limit = self.fit.px_to_len(MIN_PATTERN_PX);
        let is_fine = h.min_spacing().is_some_and(|repeat| repeat < limit);
        let lines = if is_fine {
            None
        } else {
            h.pattern_lines_in(self.cull)
        };
        let Some(lines) = lines else {
            return self.region(h, opacity);
        };
        let start = self.begin_path();
        for l in lines.iter().filter(|l| l.a != l.b) {
            if self.is_full() {
                return;
            }
            self.line_to(l, &mut None);
        }
        self.end_path_with(start, &format!(" stroke-width=\"{PATTERN_STROKE_PX}\""));
        let start = self.begin_path();
        let cull = self.cull;
        for l in lines.iter().filter(|l| l.a == l.b && cull.contains(l.a)) {
            if self.is_full() {
                return;
            }
            self.move_to(l.a, None);
            // 長さ 0 の線は描かれないことがある。
            self.out.push_str("h.01");
        }
        let dots = format!(" stroke-width=\"{DOT_PX}\" stroke-linecap=\"round\"");
        self.end_path_with(start, &dots);
    }

    /// 塗る所を、1 つの面にする。輪は表示範囲で切る（重なりの偶奇は変わらない）。
    fn region(&mut self, h: &Hatch, opacity: f64) {
        let start = self.begin_path();
        for l in &h.loops {
            let ring = l.tessellate(self.fit.px_to_len(TESSELLATION_SAGITTA_PX));
            for (i, p) in clip_ring(ring, self.cull).into_iter().enumerate() {
                if self.is_full() {
                    return;
                }
                let p = self.fit.to_px(p);
                let command = if i == 0 { 'M' } else { 'L' };
                let _ = write!(self.out, "{command}{} {}", num(p.x), num(p.y));
            }
        }
        if self.out.len() == start + PATH_START.len() {
            self.out.truncate(start);
            return;
        }
        let _ = writeln!(
            self.out,
            "\" fill=\"{}\" fill-opacity=\"{opacity}\" fill-rule=\"evenodd\" stroke=\"none\" data-id=\"{}\"/>",
            self.style.color, self.data_id
        );
    }

    /// 塗りつぶした矢印と黒丸。
    fn fill(&mut self, fill: &DimFill) {
        let outline = fill.outline(self.fit.px_to_len(TESSELLATION_SAGITTA_PX));
        let bbox = Aabb::from_points(outline.iter().copied());
        if !self.cull.intersects(&bbox) || self.is_full() {
            return;
        }
        let points = outline.iter().map(|p| {
            let p = self.fit.to_px(*p);
            format!("{},{}", num(p.x), num(p.y))
        });
        let points: Vec<String> = points.collect();
        let _ = writeln!(
            self.out,
            "<polygon points=\"{}\" fill=\"{}\" stroke=\"none\" data-id=\"{}\"/>",
            points.join(" "),
            self.style.color,
            self.data_id
        );
    }

    fn line(&mut self, l: &Line) {
        let (a, b) = (self.fit.to_px(l.a), self.fit.to_px(l.b));
        let _ = writeln!(
            self.out,
            "<line x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\"{}/>",
            num(a.x),
            num(a.y),
            num(b.x),
            num(b.y),
            self.style.attrs(&self.data_id)
        );
    }

    /// 上限に達したか（以降は何も書かない）。
    fn is_full(&self) -> bool {
        self.out.len() > self.max_bytes
    }

    fn circle(&mut self, c: &Circle) {
        if !self.cull.intersects(&c.bbox()) || !ring_touches(c.center, c.radius, self.cull) {
            return;
        }
        if self.fit.len_to_px(c.radius) > MAX_NATIVE_ARC_RADIUS_PX {
            self.huge_arc(&Arc::new(c.center, c.radius, 0.0, TAU));
            return;
        }
        let o = self.fit.to_px(c.center);
        let _ = writeln!(
            self.out,
            "<circle cx=\"{}\" cy=\"{}\" r=\"{}\"{}/>",
            num(o.x),
            num(o.y),
            num(self.fit.len_to_px(c.radius)),
            self.style.attrs(&self.data_id)
        );
    }

    fn arc(&mut self, a: &Arc) {
        if !self.cull.intersects(&a.bbox()) || !ring_touches(a.center, a.radius, self.cull) {
            return;
        }
        let sweep = a.sweep();
        // 1 周の円弧は、始点と終点が重なって SVG の `A` では描けない。円として書く。
        if eq_angle(sweep, TAU) {
            self.circle(&Circle::new(a.center, a.radius));
            return;
        }
        if self.fit.len_to_px(a.radius) > MAX_NATIVE_ARC_RADIUS_PX {
            self.huge_arc(a);
            return;
        }
        self.out.push_str("<path d=\"");
        self.move_to(a.start_point(), None);
        self.turn(a.radius, sweep, |t| a.point_at(t));
        let _ = writeln!(self.out, "\"{}/>", self.style.attrs(&self.data_id));
    }

    /// 円弧を `A` で、書きかけの `<path>` に続ける。ペンは弧の始点にあること。
    ///
    /// `sweep` は中心角（反時計回りが正）、`point_at` は弧に沿ったパラメータ（始点が 0、終点が 1）の点。
    fn turn(&mut self, radius: f64, sweep: f64, point_at: impl Fn(f64) -> Point2) {
        let r = num(self.fit.len_to_px(radius));
        // モデルの反時計回りは、画像でも（Y を反転しているので）反時計回りに見える。
        // SVG の sweep-flag は 1 が「角度が増える向き」= 画像（Y が下向き）では時計回りなので、0 になる。
        let clockwise = i32::from(sweep < 0.0);
        let mut n = 1_u32;
        while sweep.abs() > f64::from(n) * MAX_SWEEP_PER_COMMAND {
            n += 1;
        }
        for i in 1..=n {
            let to = self.fit.to_px(point_at(f64::from(i) / f64::from(n)));
            let (x, y) = (num(to.x), num(to.y));
            let _ = write!(self.out, "A{r} {r} 0 0 {clockwise} {x} {y}");
        }
    }

    /// 半径が桁違いに大きい円・円弧。**表示範囲に見える角度の窓だけ**を折れ線にして書く。
    ///
    /// 全周を折れ線にすると、分割数の上限（`cad-core` の `tessellate`）で 1 辺が長くなり、
    /// 見えている部分が円から大きくずれる（半径 1e7 で数単位）。窓だけなら分割は少なくて済み、
    /// 許容誤差（[`TESSELLATION_SAGITTA_PX`]）を守れる。
    fn huge_arc(&mut self, a: &Arc) {
        let Some((window_start, window_sweep)) = angular_window(a.center, self.cull) else {
            return;
        };
        let sagitta = self.fit.px_to_len(TESSELLATION_SAGITTA_PX);
        // 窓を円弧の始点からの角度に直し、円弧の範囲 [0, sweep] と重なる区間を取る。
        // 窓が 0 をまたぐ（2π 戻した窓も見る）ので、2 通り試す。
        let offset = wrap_2pi(window_start - a.start_angle);
        let sweep = a.sweep();
        for shift in [0.0, -TAU] {
            let lo = (offset + shift).max(0.0);
            let hi = (offset + shift + window_sweep).min(sweep);
            // 掃引がほぼ 0 の円弧は `Arc::sweep` が 1 周と読むので、入れない。
            if !eq_angle(hi - lo, 0.0) && hi > lo {
                let piece = Arc::new(a.center, a.radius, a.start_angle + lo, a.start_angle + hi);
                let points = piece.tessellate(sagitta);
                self.path(chords(&points), false);
            }
        }
    }

    /// 区間の列。1 つごとに表示範囲で切り、つながっている区間は続けて 1 つの `<path>` にする。
    ///
    /// `out` へ直接書き、上限（`max_bytes`）を超えたらその場で打ち切る（頂点が数百万あっても、
    /// 上限を超えたぶんは書かない）。
    fn path(&mut self, segments: impl Iterator<Item = Segment>, closed: bool) {
        let start = self.begin_path();
        let mut pen = None;
        let mut unbroken = true;
        for segment in segments {
            if self.is_full() {
                return;
            }
            unbroken &= match segment {
                Segment::Line(l) => self.line_to(&l, &mut pen),
                Segment::Arc(a) => self.arc_to(&a, &mut pen),
            };
        }
        self.end_path(start, closed && unbroken);
    }

    /// `<path>` を書き始める。返すのは、書き始めた位置（[`Self::end_path`] に渡す）。
    fn begin_path(&mut self) -> usize {
        let start = self.out.len();
        self.out.push_str(PATH_START);
        start
    }

    /// 書きかけの `<path>` を終える。範囲の中に何も書いていなければ、`<path>` ごと消す。
    fn end_path(&mut self, start: usize, closed: bool) {
        if closed && self.out.len() > start + PATH_START.len() {
            self.out.push('Z');
        }
        self.end_path_with(start, "");
    }

    /// [`Self::end_path`] と同じ。`extra` は足す属性（先頭に空白つき）。
    fn end_path_with(&mut self, start: usize, extra: &str) {
        if self.out.len() == start + PATH_START.len() {
            self.out.truncate(start);
            return;
        }
        let _ = writeln!(self.out, "\"{}{extra}/>", self.style.attrs(&self.data_id));
    }

    /// 書きかけの `<path>` のペンを `at` へ動かす。もうそこにあれば何も書かない。
    fn move_to(&mut self, at: Point2, pen: Option<Point2>) {
        if !pen.is_some_and(|p| p.eq_tol(at)) {
            let at = self.fit.to_px(at);
            let _ = write!(self.out, "M{} {}", num(at.x), num(at.y));
        }
    }

    /// 線分のうち表示範囲に入る所を、書きかけの `<path>` に続ける。全体を書いたら真。
    ///
    /// `pen` はペンの位置。終点まで書けなかったら上げる（`None`）。
    fn line_to(&mut self, l: &Line, pen: &mut Option<Point2>) -> bool {
        let Some(clipped) = l.clip_to(self.cull) else {
            *pen = None;
            return false;
        };
        self.move_to(clipped.a, *pen);
        let b = self.fit.to_px(clipped.b);
        let _ = write!(self.out, "L{} {}", num(b.x), num(b.y));
        let reached = clipped.b.eq_tol(l.b);
        *pen = reached.then_some(clipped.b);
        reached && clipped.a.eq_tol(l.a)
    }

    /// 円弧の区間を、書きかけの `<path>` に続ける。約束は [`Self::line_to`] と同じ。
    ///
    /// 半径が大きすぎなければ、見えない所も含めて全体を `A` で書く（円弧の図形と同じ）。
    fn arc_to(&mut self, a: &ArcSegment, pen: &mut Option<Point2>) -> bool {
        let visible = visible_params(a, self.cull);
        if visible.is_empty() {
            *pen = None;
            return false;
        }
        if self.fit.len_to_px(a.radius()) > MAX_NATIVE_ARC_RADIUS_PX {
            return self.flat_arc_to(a, &visible, pen);
        }
        self.move_to(a.start(), *pen);
        self.turn(a.radius(), a.sweep(), |t| a.point_at(t));
        *pen = Some(a.end());
        true
    }

    /// 半径が桁違いに大きい（拡大して見ているか、ほとんど平らな）円弧の区間の、`visible` の所だけを
    /// 折れ線で続ける。
    fn flat_arc_to(
        &mut self,
        a: &ArcSegment,
        visible: &[(f64, f64)],
        pen: &mut Option<Point2>,
    ) -> bool {
        let sagitta = self.fit.px_to_len(TESSELLATION_SAGITTA_PX);
        for &(from, to) in visible {
            // 見える所だけを 1 つの弧と見れば、分割は少なくて済み、許容誤差を守れる。
            let bulge = (a.sweep() * (to - from) / 4.0).tan();
            let points = match Segment::new(a.point_at(from), a.point_at(to), bulge) {
                Segment::Line(l) => vec![l.a, l.b],
                Segment::Arc(part) => part.tessellate(sagitta),
            };
            self.move_to(points[0], *pen);
            for p in &points[1..] {
                let p = self.fit.to_px(*p);
                let _ = write!(self.out, "L{} {}", num(p.x), num(p.y));
            }
            *pen = points.last().copied();
        }
        let reached = visible.last().is_some_and(|(_, to)| *to >= 1.0);
        if !reached {
            *pen = None;
        }
        visible == [(0.0, 1.0)]
    }
}

/// 点列を順に結ぶ線分。
fn chords(points: &[Point2]) -> impl Iterator<Item = Segment> + '_ {
    points
        .windows(2)
        .map(|w| Segment::Line(Line::new(w[0], w[1])))
}

/// 円弧の区間のうち、矩形 `rect` に入っている所（弧に沿ったパラメータの範囲の列）。
fn visible_params(a: &ArcSegment, rect: Aabb) -> Vec<(f64, f64)> {
    let bbox = a.bbox();
    if rect.contains_aabb(&bbox) {
        return vec![(0.0, 1.0)];
    }
    if !rect.intersects(&bbox) {
        return Vec::new();
    }
    // 矩形の辺を横切る所で区切ると、区切りと区切りの間は丸ごと中か丸ごと外になる。
    let corners = [
        rect.min,
        Point2::new(rect.max.x, rect.min.y),
        rect.max,
        Point2::new(rect.min.x, rect.max.y),
    ];
    let mut cuts = vec![0.0, 1.0];
    for (i, corner) in corners.iter().enumerate() {
        let edge = Line::new(*corner, corners[(i + 1) % 4]);
        let crossings = line_arc_segment(&edge, a);
        cuts.extend(
            crossings
                .iter()
                .map(|p| a.closest_param(*p).clamp(0.0, 1.0)),
        );
    }
    cuts.sort_by(f64::total_cmp);
    let mut visible: Vec<(f64, f64)> = Vec::new();
    for w in cuts.windows(2) {
        let (from, to) = (w[0], w[1]);
        if from < to && rect.contains(a.point_at(0.5 * (from + to))) {
            match visible.last_mut() {
                // 辺に触れただけの所では区切らない。
                Some(last) if last.1 >= from => last.1 = to,
                _ => visible.push((from, to)),
            }
        }
    }
    visible
}

/// 半径 `radius` の円周が、矩形 `rect` と交わりうるか（矩形が円の内側に丸ごと入るときと、
/// 円が矩形から離れているときは `false`）。円周上の点までの距離は、矩形の最も近い点から
/// 最も遠い角までの範囲を取る。
///
/// 円弧にも使う（弧の範囲までは見ない。円周が通らなければ弧も通らない、という十分条件）。
fn ring_touches(center: Point2, radius: f64, rect: Aabb) -> bool {
    let nearest = Point2::new(
        center.x.clamp(rect.min.x, rect.max.x),
        center.y.clamp(rect.min.y, rect.max.y),
    );
    let far_x = (center.x - rect.min.x)
        .abs()
        .max((center.x - rect.max.x).abs());
    let far_y = (center.y - rect.min.y)
        .abs()
        .max((center.y - rect.max.y).abs());
    let (near, far) = (center.dist(nearest), far_x.hypot(far_y));
    near <= radius && radius <= far
}

/// 中心 `center` から矩形 `rect` が見える角度の窓 `(開始角, 掃引角)` [rad]。
///
/// 中心が矩形の中や縁にあるとき、窓が半周以上になるとき（= 巨大な円が矩形を横切ることがありえないとき）は `None`。
/// 窓は少し広げてある（端の折れ線の頂点が矩形の中へ入るように）。
fn angular_window(center: Point2, rect: Aabb) -> Option<(f64, f64)> {
    let toward = |p: Point2| (p.y - center.y).atan2(p.x - center.x);
    let reference = toward(rect.center());
    let corners = [
        rect.min,
        Point2::new(rect.max.x, rect.min.y),
        rect.max,
        Point2::new(rect.min.x, rect.max.y),
    ];
    let (lo, hi) = corners
        .iter()
        .map(|c| wrap_signed(toward(*c) - reference))
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), d| {
            (lo.min(d), hi.max(d))
        });
    let span = hi - lo;
    if !span.is_finite() || span >= PI {
        return None;
    }
    let pad = span * WINDOW_PAD_RATIO;
    Some((reference + lo - pad, span + 2.0 * pad))
}

/// 閉じた輪を矩形で切る。切った所は矩形の辺に沿ってつながる。
fn clip_ring(mut ring: Vec<Point2>, area: Aabb) -> Vec<Point2> {
    if ring.iter().all(|p| area.contains(*p)) {
        return ring;
    }
    // 辺から内側へ向かう向きと、その向きで測った辺の位置。
    let sides = [
        (Vec2::new(1.0, 0.0), area.min.x),
        (Vec2::new(-1.0, 0.0), -area.max.x),
        (Vec2::new(0.0, 1.0), area.min.y),
        (Vec2::new(0.0, -1.0), -area.max.y),
    ];
    for (inward, edge) in sides {
        // 正なら中。
        let depth = |p: Point2| (p - Point2::ORIGIN).dot(inward) - edge;
        let mut kept = Vec::with_capacity(ring.len());
        for (i, &to) in ring.iter().enumerate() {
            let from = ring[(i + ring.len() - 1) % ring.len()];
            let (d0, d1) = (depth(from), depth(to));
            if (d0 < 0.0) != (d1 < 0.0) {
                kept.push(from.lerp(to, d0 / (d0 - d1)));
            }
            if d1 >= 0.0 {
                kept.push(to);
            }
        }
        ring = kept;
    }
    ring
}

/// 数値を SVG に書く形にする（小数 3 桁まで、末尾の 0 は落とす）。
fn num(v: f64) -> String {
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" || s.is_empty() {
        "0".to_owned()
    } else {
        s.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use cad_core::command::{
        AddEntities, AddLayer, DefineComponent, InsertInstance, SetLayerProperties,
    };
    use cad_core::component::{DefinitionTable, Placement};
    use cad_core::geom::{HatchLine, PolyVertex, Polyline, Xline};
    use cad_core::layer::LineType;
    use cad_core::{ColorSpec, Entity, LayerId};

    use super::super::fit::Px;
    use super::super::raster;
    use super::*;

    /// テストの図面の印。
    const TAG: crate::ids::DrawingTag = crate::ids::DrawingTag {
        session: 0,
        serial: 1,
    };

    /// テストで使う、十分に大きい上限。
    const TEST_MAX_BYTES: usize = 64 * 1024 * 1024;

    fn region(x0: f64, y0: f64, x1: f64, y1: f64) -> Aabb {
        Aabb::new(Point2::new(x0, y0), Point2::new(x1, y1))
    }

    /// 0..10 の範囲を 100 × 100 px にする（10 px / 単位。Y は 10 - y を 10 倍）。
    fn fit10() -> Fit {
        Fit::new(region(0.0, 0.0, 10.0, 10.0), 100, 100).unwrap()
    }

    fn doc_with(entities: Vec<Entity>) -> Document {
        let mut doc = Document::new();
        doc.apply(Box::new(AddEntities::many("ADD", entities)))
            .unwrap();
        doc
    }

    fn add_layer(doc: &mut Document, name: &str, color: u8) -> LayerId {
        doc.apply(Box::new(AddLayer::new(name.to_owned(), AciColor(color))))
            .unwrap();
        doc.layers().by_name(name).unwrap()
    }

    fn on_zero(g: Geometry) -> Entity {
        Entity::new(g, LayerId::ZERO)
    }

    fn line(x0: f64, y0: f64, x1: f64, y1: f64) -> Geometry {
        Geometry::Line(Line::new(Point2::new(x0, y0), Point2::new(x1, y1)))
    }

    fn arc(cx: f64, cy: f64, r: f64, start_deg: f64, end_deg: f64) -> Geometry {
        Geometry::Arc(Arc::new(
            Point2::new(cx, cy),
            r,
            start_deg.to_radians(),
            end_deg.to_radians(),
        ))
    }

    fn svg_of(doc: &Document, fit: &Fit, bg: Background) -> (String, Stats) {
        let (svg, stats) = draw(doc, TAG, fit, bg, TEST_MAX_BYTES).unwrap();
        raster::parse(&svg).unwrap_or_else(|e| panic!("SVG を読めない: {e}\n{svg}"));
        (svg, stats)
    }

    /// 図形の要素の行（背景の rect と外側の g を除く）。
    fn elements(svg: &str) -> Vec<&str> {
        svg.lines()
            .filter(|l| {
                l.starts_with("<line") || l.starts_with("<circle") || l.starts_with("<path")
            })
            .collect()
    }

    /// 要素の属性 `name="..."` の値。
    fn attr<'a>(element: &'a str, name: &str) -> &'a str {
        let key = format!(" {name}=\"");
        let start = element
            .find(&key)
            .unwrap_or_else(|| panic!("{name} が無い: {element}"))
            + key.len();
        let len = element[start..].find('"').unwrap();
        &element[start..start + len]
    }

    /// 画素 (x, y) の周り 1 px 以内に、背景と違う色があるか。
    fn inked(pm: &resvg::tiny_skia::Pixmap, x: i64, y: i64, bg: (u8, u8, u8)) -> bool {
        for dy in -1..=1 {
            for dx in -1..=1 {
                let (px, py) = (x + dx, y + dy);
                let (Ok(px), Ok(py)) = (u32::try_from(px), u32::try_from(py)) else {
                    continue;
                };
                if let Some(c) = pm.pixel(px, py) {
                    if (c.red(), c.green(), c.blue()) != bg {
                        return true;
                    }
                }
            }
        }
        false
    }

    const DARK_BG: (u8, u8, u8) = (10, 10, 10);

    #[allow(
        clippy::cast_possible_truncation,
        reason = "テストの画素位置（0..100 の範囲）を丸めるだけ"
    )]
    fn to_px_index(v: f64) -> i64 {
        v.round() as i64
    }

    #[test]
    fn line_is_written_in_image_pixels_with_y_flipped() {
        let doc = doc_with(vec![on_zero(line(0.0, 0.0, 10.0, 4.0))]);
        let (svg, stats) = svg_of(&doc, &fit10(), Background::Dark);
        let els = elements(&svg);
        assert_eq!(els.len(), 1, "{svg}");
        let l = els[0];
        // モデルの (0, 0) は画像の左下、(10, 4) は右端で下から 40 px。
        assert_eq!(attr(l, "x1"), "0");
        assert_eq!(attr(l, "y1"), "100");
        assert_eq!(attr(l, "x2"), "100");
        assert_eq!(attr(l, "y2"), "60");
        assert_eq!(
            stats,
            Stats {
                drawn: 1,
                outside_view: 0,
                hidden: 0
            }
        );
    }

    #[test]
    fn svg_has_the_requested_size_and_a_background() {
        let doc = Document::new();
        let fit = Fit::new(region(0.0, 0.0, 10.0, 10.0), 320, 200).unwrap();
        let (svg, _) = svg_of(&doc, &fit, Background::Light);
        assert!(
            svg.contains("width=\"320\" height=\"200\" viewBox=\"0 0 320 200\""),
            "{svg}"
        );
        assert!(svg.contains("fill=\"#ffffff\""), "{svg}");
        let (svg, _) = svg_of(&doc, &fit, Background::Dark);
        assert!(svg.contains("fill=\"#0a0a0a\""), "{svg}");
        assert!(elements(&svg).is_empty());
    }

    #[test]
    fn circle_is_a_circle_element() {
        let doc = doc_with(vec![on_zero(Geometry::Circle(Circle::new(
            Point2::new(5.0, 5.0),
            2.0,
        )))]);
        let (svg, _) = svg_of(&doc, &fit10(), Background::Dark);
        let els = elements(&svg);
        assert_eq!(els.len(), 1);
        assert!(els[0].starts_with("<circle"), "{}", els[0]);
        assert_eq!(attr(els[0], "cx"), "50");
        assert_eq!(attr(els[0], "cy"), "50");
        assert_eq!(attr(els[0], "r"), "20");
    }

    /// 文字は字の線を 1 つの `<path>` で、レイヤが破線でも実線で書く。PNG でも字の線の所に色が付く。
    #[test]
    fn a_text_is_drawn_with_its_own_strokes() {
        let text = Text::new(Point2::new(1.0, 3.0), 4.0, "図A");
        let mut doc = doc_with(vec![on_zero(Geometry::Text(text.clone()))]);
        doc.apply(Box::new(
            SetLayerProperties::new(LayerId::ZERO).linetype(LineType::Dashed),
        ))
        .unwrap();
        let fit = Fit::new(region(0.0, 0.0, 12.0, 12.0), 240, 240).unwrap();
        let (svg, stats) = svg_of(&doc, &fit, Background::Dark);
        assert_eq!(stats.drawn, 1);
        let els = elements(&svg);
        assert_eq!(els.len(), 1, "{svg}");
        assert!(!els[0].contains("stroke-dasharray"));
        assert_eq!(attr(els[0], "d").matches('M').count(), text.strokes().len());

        let pm = raster::svg_to_pixmap(&svg);
        for p in text.strokes().into_iter().flatten() {
            let at = fit.to_px(p);
            assert!(inked(&pm, to_px_index(at.x), to_px_index(at.y), DARK_BG));
        }
        // 読めないほど小さければ、線 1 本。
        let small = Fit::new(region(0.0, 0.0, 400.0, 400.0), 240, 240).unwrap();
        let (svg, _) = svg_of(&doc, &small, Background::Dark);
        assert_eq!(attr(elements(&svg)[0], "d").matches('L').count(), 1);
        // 範囲の外の文字は描かない。
        let far = Fit::new(region(50.0, 50.0, 60.0, 60.0), 240, 240).unwrap();
        assert_eq!(svg_of(&doc, &far, Background::Dark).1.outside_view, 1);
    }

    /// 寸法は、線・塗りつぶした矢印・字を、画面と同じ場所に、レイヤが破線でも実線で書く。
    #[test]
    fn a_dimension_is_drawn_from_its_parts() {
        let shape = cad_core::DimShape::Linear {
            a: Point2::new(2.0, 2.0),
            b: Point2::new(22.0, 2.0),
            angle: None,
            line_at: Point2::new(2.0, 10.0),
        };
        let dim = Dimension::new(shape, cad_core::DimStyle::default());
        let mut doc = doc_with(vec![on_zero(Geometry::Dimension(Box::new(dim.clone())))]);
        doc.apply(Box::new(
            SetLayerProperties::new(LayerId::ZERO).linetype(LineType::Dashed),
        ))
        .unwrap();
        let fit = Fit::new(region(0.0, 0.0, 24.0, 24.0), 480, 480).unwrap();
        let (svg, stats) = svg_of(&doc, &fit, Background::Dark);
        assert_eq!(stats.drawn, 1);
        assert!(!svg.contains("stroke-dasharray"));
        let count = |tag: &str| svg.matches(tag).count();
        assert_eq!(
            (count("<line"), count("<polygon"), count("<path")),
            (3, 2, 1)
        );

        let pm = raster::svg_to_pixmap(&svg);
        let parts = dim.parts();
        let middles = parts.lines.iter().map(|l| l.a.lerp(l.b, 0.3));
        let on_text = parts.text.strokes().into_iter().flatten();
        // 矢印の中ほど。線だけなら塗られない、少し脇の点も見る。
        let arrows = [Point2::new(4.0, 10.0), Point2::new(4.0, 10.2)];
        for p in middles.chain(on_text).chain(arrows) {
            let at = fit.to_px(p);
            let is_inked = inked(&pm, to_px_index(at.x), to_px_index(at.y), DARK_BG);
            assert!(is_inked, "{p:?}");
        }
    }

    /// 塗りは穴を残し、あとから足しても線の下に、模様は線と点で、細かすぎれば薄い面で書く。
    #[test]
    fn a_fill_is_drawn_under_the_lines_with_its_holes() {
        let ring = |a: f64, b: f64| Polyline::rectangle(Point2::new(a, a), Point2::new(b, b));
        let hatch = |fill| Hatch::new(vec![ring(1.0, 9.0), ring(4.0, 6.0)], fill).unwrap();
        let with = |fill| {
            let geoms = [line(0.0, 2.0, 10.0, 2.0), Geometry::Hatch(hatch(fill))];
            doc_with(geoms.map(on_zero).to_vec())
        };
        let fit = fit10();
        let shade = |svg: &str, x: f64, y: f64| {
            let at = fit.to_px(Point2::new(x, y));
            let pm = raster::svg_to_pixmap(svg);
            let (x, y) = (to_px_index(at.x), to_px_index(at.y));
            pm.pixel(x.try_into().unwrap(), y.try_into().unwrap())
                .unwrap()
                .red()
        };
        let (svg, stats) = svg_of(&with(HatchFill::Solid), &fit, Background::Dark);
        assert_eq!(stats.drawn, 2);
        assert!(svg.find("<path").unwrap() < svg.find("<line").unwrap());
        let half = shade(&svg, 3.0, 7.0);
        assert!((110..150).contains(&half), "{half}");
        assert_eq!(shade(&svg, 5.0, 5.0), DARK_BG.0, "穴");
        assert_eq!(shade(&svg, 0.5, 5.0), DARK_BG.0, "外");

        // 横線 1 本おき（y = 0, 1, 2, …）と、2 ごとの点。
        let mut dots = HatchLine::parallel(Point2::new(0.0, 0.5), 0.0, 1.0);
        dots.dashes = vec![0.0, -2.0];
        let rows = HatchLine::parallel(Point2::ORIGIN, 0.0, 1.0);
        let (svg, _) = svg_of(
            &with(HatchFill::Lines(vec![rows, dots])),
            &fit,
            Background::Dark,
        );
        assert_eq!(svg.matches("<path").count(), 2);
        assert!(!svg.contains("fill-opacity"));
        for (x, y, expected) in [
            (3.0, 7.0, true),
            (2.0, 7.5, true),
            (3.0, 7.5, false),
            (5.0, 5.0, false),
        ] {
            let lit = shade(&svg, x, y) > 60;
            assert_eq!(lit, expected, "{x} {y}");
        }

        // 線にすると潰れる模様は、詰まっているほど濃い面になる。
        for (spacing, expected) in [(0.28, 85..115), (0.2, 115..150)] {
            let fine = HatchFill::Lines(vec![HatchLine::parallel(Point2::ORIGIN, 0.7, spacing)]);
            let (svg, _) = svg_of(&with(fine), &fit, Background::Dark);
            let faint = shade(&svg, 3.0, 7.0);
            assert!(expected.contains(&faint), "{spacing}: {faint}");
        }
    }

    /// 拡大して輪が画面の外へ出ても、塗った所と穴は変わらず、巨大な座標は書かない。
    #[test]
    fn a_clipped_fill_keeps_its_holes() {
        let ring = |a: f64, b: f64| Polyline::rectangle(Point2::new(a, a), Point2::new(b, b));
        let loops = vec![ring(-1.0e6, 1.0e6), ring(5.0, 1.0e5), ring(8.0, 9.0)];
        let fill = Hatch::new(loops, HatchFill::Solid).unwrap();
        let fit = fit10();
        let doc = doc_with(vec![on_zero(Geometry::Hatch(fill))]);
        let (svg, _) = svg_of(&doc, &fit, Background::Dark);
        let pm = raster::svg_to_pixmap(&svg);
        for (x, y, filled) in [(2.0, 2.0, true), (7.0, 7.0, false), (8.5, 8.5, true)] {
            let at = fit.to_px(Point2::new(x, y));
            let lit = inked(&pm, to_px_index(at.x), to_px_index(at.y), DARK_BG);
            assert_eq!(lit, filled, "{x} {y}");
        }
        assert!(svg.len() < 1_000, "{svg}");
        // 画面の外の塗りは、描いた数に入れない。
        let away = Hatch::new(vec![ring(20.0, 30.0)], HatchFill::Solid).unwrap();
        let doc = doc_with(vec![on_zero(Geometry::Hatch(away))]);
        assert_eq!(svg_of(&doc, &fit, Background::Dark).1.outside_view, 1);
    }

    /// 注記 1 万個の図面全体を、既定の大きさの PNG にできる（途中の SVG が上限に収まる）。
    #[test]
    fn ten_thousand_texts_fit_in_the_raster_limit() {
        let notes = (0..10_000_u32).map(|i| {
            let at = Point2::new(f64::from(i % 100) * 20.0, f64::from(i / 100) * 15.0);
            on_zero(Geometry::Text(Text::new(at, 3.0, "部品番号 A-102")))
        });
        let doc = doc_with(notes.collect());
        let fit = Fit::new(region(0.0, 0.0, 2000.0, 1500.0), 1024, 768).unwrap();
        let (svg, stats) = svg_of(&doc, &fit, Background::Dark);
        assert_eq!(stats.drawn, 10_000);
        assert!(svg.len() < crate::render::MAX_RASTER_SVG_BYTES);
    }

    /// 上限を超えたら、長い文字 1 つの途中でも書くのをやめる。
    #[test]
    fn a_long_text_stops_at_the_limit() {
        let text = Text {
            wrap_width: Some(300.0),
            ..Text::new(Point2::new(0.0, 100.0), 4.0, "図".repeat(20_000))
        };
        let doc = doc_with(vec![on_zero(Geometry::Text(text))]);
        let fit = Fit::new(region(0.0, 0.0, 400.0, 400.0), 1024, 1024).unwrap();
        let mut out = String::new();
        let max = 10_000;
        assert!(write_svg(&mut out, &doc, TAG, &fit, Background::Dark, max).is_err());
        assert!(out.len() < max + 200, "{}", out.len());
    }

    #[test]
    fn arc_uses_the_a_command_with_the_ccw_sweep_flag() {
        // 中心 (5, 5)・半径 3 の 0°..90°。始点 (8, 5) → 画像 (80, 50)、終点 (5, 8) → (50, 20)。
        let doc = doc_with(vec![on_zero(arc(5.0, 5.0, 3.0, 0.0, 90.0))]);
        let (svg, _) = svg_of(&doc, &fit10(), Background::Dark);
        let d = attr(elements(&svg)[0], "d");
        assert_eq!(d, "M80 50A30 30 0 0 0 50 20", "{svg}");

        // 270° の弧は 90° ずつに分ける。終点 (5, 2) → (50, 80)。
        let doc = doc_with(vec![on_zero(arc(5.0, 5.0, 3.0, 0.0, 270.0))]);
        let (svg, _) = svg_of(&doc, &fit10(), Background::Dark);
        let d = attr(elements(&svg)[0], "d");
        assert_eq!(
            d, "M80 50A30 30 0 0 0 50 20A30 30 0 0 0 20 50A30 30 0 0 0 50 80",
            "{svg}"
        );
    }

    /// 円弧の図形は、中心角がいくつでも元の円の上に書かれる。
    ///
    /// `A` 1 つで書くと、半円に近い弧は端点と半径の丸めだけで中心が 0.3 px ほどずれ（半径 100 px）、
    /// 1 周に近い弧は両端が同じ座標に丸まって何も描かれない。
    #[test]
    fn arcs_are_written_on_their_circle() {
        let fit = Fit::new(region(0.0, 0.0, 40.0, 40.0), 400, 400).unwrap();
        for k in 0..40_u32 {
            let k = f64::from(k);
            let (cx, cy, r) = (20.0 + k * 0.037, 20.0 - k * 0.019, 10.0 + k * 0.137);
            for degrees in [
                1.0, 90.0, 120.0, 179.9, 180.0, 180.1, 270.0, 359.0, 359.999_99,
            ] {
                let from = 9.0 * k;
                let d = path_of_geometry(arc(cx, cy, r, from, from + degrees), &fit);
                let what = format!("中心 ({cx}, {cy})・半径 {r} の {from}° から {degrees}°: {d}");
                let center = fit.to_px(Point2::new(cx, cy));
                let (center, r_px) = (Point2::new(center.x, center.y), fit.len_to_px(r));
                let mut swept = 0.0;
                for g in read_path(&d) {
                    let Geometry::Arc(a) = g else {
                        panic!("{what}");
                    };
                    for step in 0..=8 {
                        let off = a.point_at(f64::from(step) / 8.0).dist(center) - r_px;
                        assert!(off.abs() < 0.01, "円から {off} px 外れている（{what}）");
                    }
                    swept += a.sweep().to_degrees();
                }
                assert!((swept - degrees).abs() < 0.01, "{swept}° 回った（{what}）");
            }
        }
    }

    /// SVG のフラグの向きを、式ではなく画素で確かめる（Y の反転で sweep の向きが変わる点）。
    #[test]
    fn arc_is_drawn_on_the_correct_side() {
        let c = 5.0;
        let at = |deg: f64, r: f64| -> (i64, i64) {
            let (s, co) = deg.to_radians().sin_cos();
            // fit10: x = 10 * x、y = 10 * (10 - y)
            (
                to_px_index(10.0 * (c + r * co)),
                to_px_index(10.0 * (10.0 - (c + r * s))),
            )
        };
        // 90° の弧: 45° の位置は描かれ、反対側の 225° は描かれない。
        let doc = doc_with(vec![on_zero(arc(c, c, 3.0, 0.0, 90.0))]);
        let (svg, _) = svg_of(&doc, &fit10(), Background::Dark);
        let pm = raster::svg_to_pixmap(&svg);
        let (x, y) = at(45.0, 3.0);
        assert!(inked(&pm, x, y, DARK_BG), "45° が描かれていない");
        let (x, y) = at(225.0, 3.0);
        assert!(
            !inked(&pm, x, y, DARK_BG),
            "225° に描かれている（向きが逆）"
        );

        // 270° の弧（0°→270°）: 135° は描かれ、欠けた 315° は描かれない。
        let doc = doc_with(vec![on_zero(arc(c, c, 3.0, 0.0, 270.0))]);
        let (svg, _) = svg_of(&doc, &fit10(), Background::Dark);
        let pm = raster::svg_to_pixmap(&svg);
        for deg in [45.0, 135.0, 225.0] {
            let (x, y) = at(deg, 3.0);
            assert!(inked(&pm, x, y, DARK_BG), "{deg}° が描かれていない");
        }
        let (x, y) = at(315.0, 3.0);
        assert!(
            !inked(&pm, x, y, DARK_BG),
            "315° に描かれている（回る側が逆）"
        );

        // 開始角が終了角より大きい（0 をまたぐ）弧: 300°→60° は 120° の弧で 0° を通る。
        let doc = doc_with(vec![on_zero(arc(c, c, 3.0, 300.0, 60.0))]);
        let (svg, _) = svg_of(&doc, &fit10(), Background::Dark);
        let pm = raster::svg_to_pixmap(&svg);
        let (x, y) = at(0.0, 3.0);
        assert!(inked(&pm, x, y, DARK_BG), "0° が描かれていない");
        let (x, y) = at(180.0, 3.0);
        assert!(!inked(&pm, x, y, DARK_BG), "180° に描かれている");
    }

    /// 1 周の円弧（開始角 = 終了角）は円として書く。`A` では始点と終点が重なって何も描かれない。
    #[test]
    fn full_turn_arc_is_drawn_as_a_circle() {
        for (s, e) in [(0.0, 360.0), (30.0, 30.0), (0.0, 0.0)] {
            let doc = doc_with(vec![on_zero(arc(5.0, 5.0, 3.0, s, e))]);
            let (svg, _) = svg_of(&doc, &fit10(), Background::Dark);
            let els = elements(&svg);
            assert_eq!(els.len(), 1, "{s}..{e}");
            assert!(els[0].starts_with("<circle"), "{s}..{e}: {}", els[0]);
            assert_eq!(attr(els[0], "r"), "30");
            let pm = raster::svg_to_pixmap(&svg);
            assert!(
                inked(&pm, 80, 50, DARK_BG),
                "{s}..{e}: 円周が描かれていない"
            );
        }
    }

    #[test]
    fn xline_is_clipped_to_the_view() {
        // 原点が桁違いに遠くても、書く座標は画像の近くに収まる。
        let far = Xline::at_angle(Point2::new(1.0e9, 1.0e9), 45.0_f64.to_radians());
        let horizontal = Xline::horizontal(Point2::new(-3.0e8, 5.0));
        let doc = doc_with(vec![
            on_zero(Geometry::Xline(far)),
            on_zero(Geometry::Xline(horizontal)),
        ]);
        let (svg, stats) = svg_of(&doc, &fit10(), Background::Dark);
        let els = elements(&svg);
        assert_eq!(els.len(), 2, "{svg}");
        for e in &els {
            for key in ["x1", "y1", "x2", "y2"] {
                let v: f64 = attr(e, key).parse().unwrap();
                assert!(
                    (-5.0..=105.0).contains(&v),
                    "{key}={v} が画像の外へ伸びている: {e}"
                );
            }
        }
        // 水平線は画像の端から端まで（線幅ぶんはみ出す）。
        let h = els[1];
        assert_eq!(attr(h, "y1"), "50");
        assert_eq!(attr(h, "y2"), "50");
        assert!(attr(h, "x1").parse::<f64>().unwrap() <= 0.0);
        assert!(attr(h, "x2").parse::<f64>().unwrap() >= 100.0);
        assert_eq!(stats.drawn, 2);
    }

    /// 範囲を外れる作図線は書かず、「描いた」とも数えない。
    #[test]
    fn xline_missing_the_view_is_not_counted_as_drawn() {
        let off = Xline::horizontal(Point2::new(0.0, 500.0));
        let doc = doc_with(vec![on_zero(Geometry::Xline(off))]);
        let (svg, stats) = svg_of(&doc, &fit10(), Background::Dark);
        assert!(elements(&svg).is_empty(), "{svg}");
        assert_eq!(stats.drawn, 0);
        assert_eq!(stats.outside_view, 1);
    }

    #[test]
    fn polyline_closed_or_open() {
        let tri = |closed| {
            Geometry::Polyline(Polyline::new(
                vec![
                    Point2::new(1.0, 1.0),
                    Point2::new(9.0, 1.0),
                    Point2::new(5.0, 8.0),
                ],
                closed,
            ))
        };
        let doc = doc_with(vec![on_zero(tri(true))]);
        let (svg, _) = svg_of(&doc, &fit10(), Background::Dark);
        let els = elements(&svg);
        assert_eq!(els.len(), 1);
        // 頂点 3 つ + 閉じる辺。閉じる印 Z がある。
        assert_eq!(attr(els[0], "d"), "M10 90L90 90L50 20L10 90Z");

        let doc = doc_with(vec![on_zero(tri(false))]);
        let (svg, _) = svg_of(&doc, &fit10(), Background::Dark);
        assert_eq!(attr(elements(&svg)[0], "d"), "M10 90L90 90L50 20");
    }

    #[test]
    fn polyline_crossing_the_view_edge_is_clipped() {
        let doc = doc_with(vec![on_zero(Geometry::Polyline(Polyline::new(
            vec![
                Point2::new(2.0, 2.0),
                Point2::new(1.0e9, 5.0),
                Point2::new(1.0e9, 8.0),
                Point2::new(2.0, 8.0),
            ],
            true,
        )))]);
        let (svg, _) = svg_of(&doc, &fit10(), Background::Dark);
        let d = elements(&svg)
            .iter()
            .map(|e| attr(e, "d"))
            .collect::<Vec<_>>()
            .join(" ");
        for n in d
            .split(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))
            .filter(|t| !t.is_empty())
        {
            let v: f64 = n.parse().unwrap();
            assert!((-5.0..=105.0).contains(&v), "{v} が画像の外: {d}");
        }
        assert!(!d.contains('Z'), "切った多角形を閉じてはいけない: {d}");
    }

    /// `(x, y, ふくらみ)` の列から作ったポリライン。
    fn polyline(vertices: &[(f64, f64, f64)], closed: bool) -> Polyline {
        Polyline::with_bulges(
            vertices
                .iter()
                .map(|(x, y, bulge)| PolyVertex::new(Point2::new(*x, *y), *bulge))
                .collect(),
            closed,
        )
    }

    /// 1 本のポリラインを描いた `<path>` の `d`。何も書かなければ空。
    fn path_of(p: &Polyline, fit: &Fit) -> String {
        path_of_geometry(Geometry::Polyline(p.clone()), fit)
    }

    fn path_of_geometry(geom: Geometry, fit: &Fit) -> String {
        let doc = doc_with(vec![on_zero(geom)]);
        let (svg, stats) = svg_of(&doc, fit, Background::Dark);
        let els = elements(&svg);
        assert_eq!(els.len(), stats.drawn, "1 本は 1 つの path: {svg}");
        els.first()
            .map_or_else(String::new, |e| attr(e, "d").to_owned())
    }

    /// `<path>` の `d` を読んだ線分と円弧（画像 px。Y は下向き）。
    ///
    /// `A` は SVG の仕様にある「端点から中心を求める式」で読む。書き手の（ふくらみの）式を使わないので、
    /// 半径や向きの印を書き間違えれば食い違いとして現れる。
    fn read_path(d: &str) -> Vec<Geometry> {
        let mut out = Vec::new();
        let (mut start, mut at) = (Point2::ORIGIN, Point2::ORIGIN);
        let heads: Vec<usize> = d
            .char_indices()
            .filter(|(_, c)| c.is_ascii_uppercase())
            .map(|(i, _)| i)
            .collect();
        for (k, &i) in heads.iter().enumerate() {
            let end = heads.get(k + 1).copied().unwrap_or(d.len());
            let args: Vec<f64> = d[i + 1..end]
                .split_whitespace()
                .map(|n| n.parse().unwrap())
                .collect();
            let (shape, to) = match (&d[i..=i], args.as_slice()) {
                ("M", [x, y]) => {
                    start = Point2::new(*x, *y);
                    at = start;
                    continue;
                }
                ("L", [x, y]) => {
                    let to = Point2::new(*x, *y);
                    (Geometry::Line(Line::new(at, to)), to)
                }
                ("Z", []) => (Geometry::Line(Line::new(at, start)), start),
                ("A", [rx, ry, turned, large, sweep, x, y]) => {
                    assert!(rx == ry && *turned == 0.0, "{d}");
                    let to = Point2::new(*x, *y);
                    let half = (at - to) * 0.5;
                    let r = rx.max(half.len());
                    let k = ((r * r - half.len_sq()).max(0.0) / half.len_sq()).sqrt();
                    let k = if large == sweep { -k } else { k };
                    let center = at.lerp(to, 0.5) + cad_core::geom::Vec2::new(half.y, -half.x) * k;
                    let (a0, a1) = ((at - center).angle(), (to - center).angle());
                    // sweep-flag 1 が角度の増える向き。
                    let arc = if *sweep == 1.0 {
                        Arc::new(center, r, a0, a1)
                    } else {
                        Arc::new(center, r, a1, a0)
                    };
                    (Geometry::Arc(arc), to)
                }
                other => panic!("読めない命令 {other:?}: {d}"),
            };
            out.push(shape);
            at = to;
        }
        out
    }

    #[test]
    fn polyline_arcs_use_the_a_command() {
        // 直線・90° の角丸（中心 (7, 3)・半径 2）・直線が 1 本につながる。
        let corner = (PI / 8.0).tan();
        let rounded = polyline(
            &[
                (1.0, 1.0, 0.0),
                (7.0, 1.0, corner),
                (9.0, 3.0, 0.0),
                (9.0, 9.0, 0.0),
            ],
            false,
        );
        assert_eq!(
            path_of(&rounded, &fit10()),
            "M10 90L70 90A20 20 0 0 0 90 70L90 10"
        );
        // 半円は 90° ずつに分けて書く。正は反時計回り（下を回る）、負は時計回り（上を回る）。
        let half = |bulge| polyline(&[(2.0, 5.0, bulge), (8.0, 5.0, 0.0)], false);
        assert_eq!(
            path_of(&half(1.0), &fit10()),
            "M20 50A30 30 0 0 0 50 80A30 30 0 0 0 80 50"
        );
        assert_eq!(
            path_of(&half(-1.0), &fit10()),
            "M20 50A30 30 0 0 1 50 20A30 30 0 0 1 80 50"
        );
        // 頂点 2 つの円は閉じる印まで付く。
        let circle = polyline(&[(2.0, 5.0, 1.0), (8.0, 5.0, 1.0)], true);
        assert_eq!(
            path_of(&circle, &fit10()),
            "M20 50A30 30 0 0 0 50 80A30 30 0 0 0 80 50A30 30 0 0 0 50 20A30 30 0 0 0 20 50Z"
        );
    }

    /// いろいろなふくらみ（直線・ほぼ直線・劣弧・半円・優弧、正負）の形が、範囲の端で切れるときも、
    /// 大きく拡大したときも、その場所に過不足なく書かれる。
    #[test]
    fn polyline_arcs_are_written_where_they_are() {
        let bulges = [
            0.0,
            0.4,
            -1.0,
            2.5,
            -0.1,
            1.0,
            -0.7,
            -6.0,
            0.001,
            0.000_000_1,
        ];
        // 目に見えない違い（書く桁の丸め 0.001 px と、平らな弧の折れ線の 0.1 px）だけを許す。
        let tolerance_px = 0.12;
        let (mut native, mut folded) = (0, 0);
        for k in 0..60_u32 {
            let vertices: Vec<PolyVertex> = (0..2 + k % 4)
                .map(|i| {
                    let (a, b) = (f64::from(7 * k + 5 * i), f64::from(3 * k + 11 * i));
                    let point = Point2::new(5.0 + 4.0 * a.sin(), 5.0 + 4.0 * b.cos());
                    PolyVertex::new(point, bulges[((k + 3 * i) % 10) as usize])
                })
                .collect();
            let p = Polyline::with_bulges(vertices, k % 2 == 0);
            let segments: Vec<Segment> = p.segments().collect();
            let on_curve = segments[k as usize % segments.len()].point_at(0.3);
            for half_view in [80.0, 5.0, 0.3, 0.001, 0.000_01] {
                let (cx, cy) = if half_view < 1.0 {
                    (on_curve.x, on_curve.y)
                } else {
                    (5.0, 5.0)
                };
                let view = region(
                    cx - half_view,
                    cy - half_view,
                    cx + half_view,
                    cy + half_view,
                );
                let fit = Fit::new(view, 400, 400).unwrap();
                let d = path_of(&p, &fit);
                let written = read_path(&d);
                let what = format!("k={k} half_view={half_view}: {p:?}\n{d}");

                // 書いたものは、どこを取っても元の形の上にある。
                for g in &written {
                    let at = |t: f64| match g {
                        Geometry::Line(l) => l.point_at(t),
                        Geometry::Arc(a) => a.point_at(t),
                        other => panic!("{other:?}"),
                    };
                    native += usize::from(matches!(g, Geometry::Arc(_)));
                    folded += usize::from(half_view < 0.01 && matches!(g, Geometry::Line(_)));
                    for step in 0..=8 {
                        let px = at(f64::from(step) / 8.0);
                        let q = fit.to_model(Px { x: px.x, y: px.y });
                        let off = fit.len_to_px(p.dist_to(q));
                        assert!(off < tolerance_px, "{off} px 外れた所に書いた（{what}）");
                    }
                }
                // 見えている所は、すべて書いてある。
                for s in &segments {
                    let local = s.length().max(half_view);
                    let near = (-20..=20).map(|i| 0.3 + f64::from(i) * 0.1 * half_view / local);
                    let along = (0..=40).map(|i| f64::from(i) / 40.0);
                    for t in along.chain(near.filter(|t| (0.0..=1.0).contains(t))) {
                        let q = s.point_at(t);
                        if !view.contains(q) {
                            continue;
                        }
                        let px = fit.to_px(q);
                        let px = Point2::new(px.x, px.y);
                        let off = written
                            .iter()
                            .map(|g| g.dist_to(&DefinitionTable::default(), px))
                            .fold(f64::INFINITY, f64::min);
                        assert!(off < tolerance_px, "{off} px 抜けている（t={t}、{what}）");
                    }
                }
            }
        }
        assert!(
            native > 300 && folded > 100,
            "`A` {native} 個、拡大したときの折れ線 {folded} 本"
        );
    }

    /// 向きと優弧を、式ではなく画素でも確かめる（円弧の [`arc_is_drawn_on_the_correct_side`] と同じ）。
    #[test]
    fn polyline_arcs_are_drawn_on_the_correct_side() {
        let at = |deg: f64| {
            let (s, c) = deg.to_radians().sin_cos();
            (to_px_index(50.0 + 30.0 * c), to_px_index(50.0 - 30.0 * s))
        };
        // 中心 (5, 5)・半径 3 の、0° から 270° までの優弧。逆にたどれば負。
        let bulge = (270.0_f64.to_radians() / 4.0).tan();
        for p in [
            polyline(&[(8.0, 5.0, bulge), (5.0, 2.0, 0.0)], false),
            polyline(&[(5.0, 2.0, -bulge), (8.0, 5.0, 0.0)], false),
        ] {
            let doc = doc_with(vec![on_zero(Geometry::Polyline(p))]);
            let (svg, _) = svg_of(&doc, &fit10(), Background::Dark);
            let pm = raster::svg_to_pixmap(&svg);
            for deg in [20.0, 45.0, 135.0, 180.0, 225.0, 250.0] {
                let (x, y) = at(deg);
                assert!(inked(&pm, x, y, DARK_BG), "{deg}° が描かれていない\n{svg}");
            }
            let (x, y) = at(315.0);
            assert!(
                !inked(&pm, x, y, DARK_BG),
                "欠けた 315° に描いている\n{svg}"
            );
            // 弦の上にも線は無い。
            assert!(!inked(&pm, 65, 65, DARK_BG), "弦を描いている\n{svg}");
        }
    }

    /// 半径が桁違いに大きい弧は、見えている所だけを折れ線で書く。
    #[test]
    fn flat_arcs_are_cut_to_the_view() {
        // 縦 2000 の弦に高さ 1 の弧（半径 5e5 単位 = 5e6 px）。範囲の中では x = 6 のほぼ垂直な線に見える。
        let p = polyline(&[(5.0, -995.0, 0.001), (5.0, 1005.0, 0.0)], false);
        let d = path_of(&p, &fit10());
        assert!(!d.contains('A') && d.len() < 200, "{d}");
        let written = read_path(&d);
        let (mut top, mut bottom) = (f64::INFINITY, f64::NEG_INFINITY);
        for g in &written {
            let Geometry::Line(l) = g else {
                panic!("{g:?}")
            };
            for q in [l.a, l.b] {
                assert!((q.x - 60.0).abs() < 0.1, "x = 60 から外れた: {d}");
                assert!((-5.0..=105.0).contains(&q.y), "画像の外まで書いた: {d}");
                (top, bottom) = (top.min(q.y), bottom.max(q.y));
            }
        }
        assert!(top <= 0.0 && bottom >= 100.0, "端まで届いていない: {d}");
    }

    /// 平らな弧の途中だけが画像の下へはみ出す形。ほかが全部見えていても、閉じる印は付けない
    /// （付けると、はみ出した所をまっすぐ結ぶ線が画像の中に出る）。
    #[test]
    fn a_polyline_cut_inside_a_flat_arc_is_not_closed() {
        // 1 単位 400 px。長さ 3600 px の弦は下端から 5 px 上にあり、弧はそこから 15 px 下がる。
        let fit = Fit::new(region(0.0, 0.0, 10.0, 10.0), 4000, 4000).unwrap();
        let p = polyline(
            &[(0.5, 0.0125, 0.0082), (9.5, 0.0125, 0.0), (5.0, 9.0, 0.0)],
            true,
        );
        let d = path_of(&p, &fit);
        assert!(!d.contains('A') && !d.contains('Z'), "{d}");
        assert_eq!(d.matches('M').count(), 2, "弧の途中で 1 回だけ切れる: {d}");
        for g in read_path(&d) {
            let Geometry::Line(l) = g else {
                panic!("{g:?}")
            };
            for t in [0.0, 0.5, 1.0] {
                let q = l.point_at(t);
                let off = fit.len_to_px(p.dist_to(fit.to_model(Px { x: q.x, y: q.y })));
                assert!(off < 0.12, "{off} px 外れた所に書いた: {d}");
            }
        }
    }

    /// 弧の囲む範囲だけが見えていて、弧そのものは見えないときは、書かず、「描いた」にも数えない。
    #[test]
    fn polyline_arcs_around_the_view_are_not_counted() {
        let quarter = (PI / 8.0).tan();
        for (what, p) in [
            (
                "範囲を囲む円",
                polyline(&[(-100.0, 5.0, 1.0), (110.0, 5.0, 1.0)], true),
            ),
            // (5, 5) を中心に半径 8 の四分円。範囲の角（7.07）の外を回り、境界ボックスだけが範囲に掛かる。
            (
                "角の外を回る弧",
                polyline(&[(13.0, 5.0, quarter), (5.0, 13.0, 0.0)], false),
            ),
            (
                "角の外を回る巨大な弧",
                polyline(
                    &[(3.0e4, 5.0, quarter), (5.0, 3.0e4, 0.0), (5.0, 4.0e4, 0.0)],
                    false,
                ),
            ),
        ] {
            let doc = doc_with(vec![on_zero(Geometry::Polyline(p.clone()))]);
            assert!(p.bbox().intersects(&fit10().view()), "{what}");
            let (svg, stats) = svg_of(&doc, &fit10(), Background::Dark);
            assert_eq!((stats.drawn, stats.outside_view), (0, 1), "{what}: {svg}");
            assert!(elements(&svg).is_empty(), "{what}: {svg}");
        }
    }

    #[test]
    fn hidden_layers_are_not_drawn() {
        let mut doc = Document::new();
        let hidden = add_layer(&mut doc, "HIDE", 1);
        doc.apply(Box::new(SetLayerProperties::new(hidden).visible(false)))
            .unwrap();
        doc.apply(Box::new(AddEntities::many(
            "ADD",
            vec![
                Entity::new(line(0.0, 0.0, 5.0, 5.0), hidden),
                on_zero(line(0.0, 10.0, 5.0, 5.0)),
            ],
        )))
        .unwrap();
        let (svg, stats) = svg_of(&doc, &fit10(), Background::Dark);
        assert_eq!(elements(&svg).len(), 1, "{svg}");
        assert_eq!(stats.hidden, 1);
        assert_eq!(stats.drawn, 1);
    }

    #[test]
    fn entities_outside_the_view_are_left_out() {
        let doc = doc_with(vec![
            on_zero(line(1.0, 1.0, 2.0, 2.0)),
            on_zero(line(100.0, 100.0, 200.0, 200.0)),
            on_zero(Geometry::Circle(Circle::new(Point2::new(-50.0, 0.0), 3.0))),
        ]);
        let (svg, stats) = svg_of(&doc, &fit10(), Background::Dark);
        assert_eq!(elements(&svg).len(), 1);
        assert_eq!(stats.drawn, 1);
        assert_eq!(stats.outside_view, 2);
    }

    #[test]
    fn linetype_becomes_a_dash_array_in_pixels() {
        let mut doc = Document::new();
        let dashed = add_layer(&mut doc, "D", 3);
        let center = add_layer(&mut doc, "C", 3);
        doc.apply(Box::new(
            SetLayerProperties::new(dashed).linetype(LineType::Dashed),
        ))
        .unwrap();
        doc.apply(Box::new(
            SetLayerProperties::new(center).linetype(LineType::Center),
        ))
        .unwrap();
        doc.apply(Box::new(AddEntities::many(
            "ADD",
            vec![
                Entity::new(line(0.0, 1.0, 9.0, 1.0), dashed),
                Entity::new(line(0.0, 2.0, 9.0, 2.0), center),
                on_zero(line(0.0, 3.0, 9.0, 3.0)),
            ],
        )))
        .unwrap();
        let (svg, _) = svg_of(&doc, &fit10(), Background::Dark);
        let els = elements(&svg);
        assert_eq!(els.len(), 3);
        assert_eq!(attr(els[0], "stroke-dasharray"), "6 4");
        assert_eq!(attr(els[1], "stroke-dasharray"), "12 3 3 3");
        assert!(
            !els[2].contains("stroke-dasharray"),
            "実線に破線: {}",
            els[2]
        );
    }

    #[test]
    fn colors_follow_aci_and_flip_white_on_light() {
        let mut doc = Document::new();
        let red = add_layer(&mut doc, "RED", 1);
        let colored = |y, number| {
            let mut entity = Entity::new(line(0.0, y, 9.0, y), red);
            entity.color = ColorSpec::Aci(AciColor(number));
            entity
        };
        doc.apply(Box::new(AddEntities::many(
            "ADD",
            vec![
                Entity::new(line(0.0, 1.0, 9.0, 1.0), red),
                on_zero(line(0.0, 2.0, 9.0, 2.0)),
                colored(3.0, 5),
                colored(4.0, 18),
                colored(5.0, 2),
            ],
        )))
        .unwrap();
        let strokes = |background| -> Vec<String> {
            let (svg, _) = svg_of(&doc, &fit10(), background);
            let elements = elements(&svg);
            let strokes = elements.iter().map(|e| attr(e, "stroke").to_owned());
            strokes.collect()
        };
        // レイヤの色（赤）、既定色（白）、図形自身の色（青・暗い赤・黄）。背景に沈む色だけを寄せる。
        let dark = ["#ff0000", "#ffffff", "#0000ff", "#9b3f3f", "#ffff00"];
        assert_eq!(strokes(Background::Dark), dark);
        let light = ["#ff0000", "#000000", "#0000ff", "#4c0000", "#9a9a00"];
        assert_eq!(strokes(Background::Light), light);
    }

    fn doc_with_instance(instance_layer_visible: bool) -> (Document, LayerId) {
        let mut doc = Document::new();
        let shown = add_layer(&mut doc, "INST", 2);
        doc.apply(Box::new(DefineComponent::new(
            "DEF",
            "部品",
            Point2::ORIGIN,
            vec![
                on_zero(line(0.0, 0.0, 2.0, 0.0)),
                on_zero(Geometry::Circle(Circle::new(Point2::new(1.0, 1.0), 0.5))),
            ],
        )))
        .unwrap();
        let def = doc.definitions().by_name("部品").unwrap();
        doc.apply(Box::new(InsertInstance::new(
            "INSERT",
            def,
            Placement::at(Point2::new(3.0, 4.0)),
            shown,
        )))
        .unwrap();
        if !instance_layer_visible {
            doc.apply(Box::new(SetLayerProperties::new(shown).visible(false)))
                .unwrap();
        }
        (doc, shown)
    }

    /// インスタンスは中身に展開する。レイヤ 0 の中身は、インスタンスのレイヤの色で描く（アプリと同じ）。
    #[test]
    fn instances_are_expanded_with_the_instance_attributes() {
        let (doc, _) = doc_with_instance(true);
        let (svg, stats) = svg_of(&doc, &fit10(), Background::Dark);
        let els = elements(&svg);
        assert_eq!(els.len(), 2, "{svg}");
        assert!(els[0].starts_with("<line") && els[1].starts_with("<circle"));
        // 配置 (3, 4): 線 (3,4)-(5,4) → 画像 (30,60)-(50,60)。円の中心 (4, 5) → (40, 50)。
        assert_eq!(attr(els[0], "x1"), "30");
        assert_eq!(attr(els[0], "y1"), "60");
        assert_eq!(attr(els[0], "x2"), "50");
        assert_eq!(attr(els[1], "cx"), "40");
        assert_eq!(attr(els[1], "cy"), "50");
        // インスタンスのレイヤは黄（ACI 2）。中身が載っているレイヤ 0（白）ではない。
        assert_eq!(attr(els[0], "stroke"), "#ffff00");
        assert_eq!(attr(els[1], "stroke"), "#ffff00");
        assert_eq!(attr(els[0], "data-id"), attr(els[1], "data-id"));
        assert_eq!(stats.drawn, 1, "インスタンス 1 つ");
    }

    /// レイヤ 0 でない中身は、自分のレイヤの色・線種で描き、レイヤを隠すと消える。中身が全部隠れた
    /// インスタンスは、非表示に数え、見せる範囲も変えない（Issue #147）。
    #[test]
    fn contents_on_their_own_layers_keep_their_looks() {
        let mut doc = doc_with(vec![on_zero(line(0.0, 0.0, 1.0, 0.0))]);
        let (walls, notes) = (add_layer(&mut doc, "壁", 1), add_layer(&mut doc, "寸法", 3));
        doc.apply(Box::new(
            SetLayerProperties::new(notes).linetype(LineType::Dashed),
        ))
        .unwrap();
        let contents = vec![
            Entity::new(line(0.0, 5.0, 3.0, 5.0), walls),
            Entity::new(line(0.0, 9.0, 90.0, 9.0), notes),
        ];
        let define = DefineComponent::new("DEF", "部品", Point2::ORIGIN, contents);
        doc.apply(Box::new(define)).unwrap();
        let def = doc.definitions().by_name("部品").unwrap();
        let at = Placement::at(Point2::ORIGIN);
        doc.apply(Box::new(InsertInstance::new(
            "INSERT",
            def,
            at,
            LayerId::ZERO,
        )))
        .unwrap();

        let looks = |doc: &Document| -> Vec<(String, bool)> {
            let (svg, _) = svg_of(doc, &fit10(), Background::Dark);
            let element = |e: &&str| (attr(e, "stroke").to_owned(), e.contains("dasharray"));
            elements(&svg).iter().map(element).collect()
        };
        let right = |doc: &Document| super::super::default_region(doc).max.x;
        let hide = |doc: &mut Document, layer| {
            let props = SetLayerProperties::new(layer).visible(false);
            doc.apply(Box::new(props)).unwrap();
        };
        let look = |color: &str, dashed| (color.to_owned(), dashed);
        let (white, red, green) = (
            look("#ffffff", false),
            look("#ff0000", false),
            look("#00ff00", true),
        );
        assert_eq!(looks(&doc), [white.clone(), red.clone(), green]);
        assert!(right(&doc) > 90.0);
        hide(&mut doc, notes);
        assert_eq!(looks(&doc), [white.clone(), red]);
        assert!(right(&doc) < 10.0, "隠した中身は、見せる範囲に数えない");
        hide(&mut doc, walls);
        assert_eq!(looks(&doc), [white]);
        let (_, stats) = svg_of(&doc, &fit10(), Background::Dark);
        assert_eq!((stats.drawn, stats.hidden, stats.outside_view), (1, 1, 0));
    }

    #[test]
    fn instance_on_a_hidden_layer_is_not_drawn() {
        let (doc, _) = doc_with_instance(false);
        let (svg, stats) = svg_of(&doc, &fit10(), Background::Dark);
        assert!(elements(&svg).is_empty(), "{svg}");
        assert_eq!(stats.hidden, 1);
    }

    /// 全種類を 1 枚に描いて、ラスタライザで読めること。
    #[test]
    fn mixed_drawing_parses() {
        let (mut doc, _) = doc_with_instance(true);
        doc.apply(Box::new(AddEntities::many(
            "ADD",
            vec![
                on_zero(line(0.0, 0.0, 10.0, 10.0)),
                on_zero(arc(5.0, 5.0, 4.0, 10.0, 200.0)),
                on_zero(Geometry::Xline(Xline::at_angle(Point2::new(2.0, 2.0), 0.3))),
                on_zero(Geometry::Polyline(Polyline::new(
                    vec![
                        Point2::new(1.0, 8.0),
                        Point2::new(3.0, 9.0),
                        Point2::new(2.0, 7.0),
                    ],
                    true,
                ))),
            ],
        )))
        .unwrap();
        let (svg, stats) = svg_of(&doc, &fit10(), Background::Dark);
        assert_eq!(stats.drawn, 5);
        assert!(elements(&svg).len() >= 6);
        let pm = raster::svg_to_pixmap(&svg);
        assert_eq!((pm.width(), pm.height()), (100, 100));
    }

    /// 半径が桁違いに大きい円は、見えている部分の位置が合う。
    #[test]
    fn huge_circle_stays_accurate_where_it_crosses_the_view() {
        // 中心 (5 - 1e7, 5)・半径 1e7 の円は (5, 5) を通り、ここでの接線は垂直。
        let r = 1.0e7;
        let doc = doc_with(vec![on_zero(Geometry::Circle(Circle::new(
            Point2::new(5.0 - r, 5.0),
            r,
        )))]);
        let (svg, stats) = svg_of(&doc, &fit10(), Background::Dark);
        assert_eq!(stats.drawn, 1);
        assert!(
            !svg.contains("<circle"),
            "巨大な円を <circle> にしてはいけない"
        );
        assert!(
            svg.len() < 20_000,
            "窓だけを書くはずが {} バイト",
            svg.len()
        );
        let pm = raster::svg_to_pixmap(&svg);
        // 画像の縦の中ほどずっと x = 50 の列に線がある（全周を粗い折れ線にすると 10 単位以上ずれる）。
        for y in (10..90).step_by(10) {
            assert!(inked(&pm, 50, y, DARK_BG), "y={y} で x=50 に線が無い");
        }
        assert!(!inked(&pm, 20, 50, DARK_BG) && !inked(&pm, 80, 50, DARK_BG));
    }

    /// 巨大な円弧でも、円弧の範囲の外は描かない（見える窓と円弧の重なりだけを書く）。
    #[test]
    fn huge_arc_respects_its_own_range() {
        let r = 1.0e7;
        // 中心 (5 - 1e7, 5)。0° 付近で (5, 5) を通り、1e-3° は約 174 単位（画像の外まで）。
        let center = Point2::new(5.0 - r, 5.0);
        let huge = |start_deg: f64, end_deg: f64| {
            let g = Geometry::Arc(Arc::new(
                center,
                r,
                start_deg.to_radians(),
                end_deg.to_radians(),
            ));
            let (svg, stats) = svg_of(&doc_with(vec![on_zero(g)]), &fit10(), Background::Dark);
            (raster::svg_to_pixmap(&svg), stats)
        };
        // 画像の上半分（モデルの y が 5 より上）は px y = 10..40、下半分は 60..90。
        let upper = |pm: &resvg::tiny_skia::Pixmap| (1..5).all(|k| inked(pm, 50, 10 * k, DARK_BG));
        let lower = |pm: &resvg::tiny_skia::Pixmap| (6..10).all(|k| inked(pm, 50, 10 * k, DARK_BG));
        let none = |pm: &resvg::tiny_skia::Pixmap, rows: std::ops::Range<i64>| {
            rows.map(|k| 10 * k).all(|y| !inked(pm, 50, y, DARK_BG))
        };

        // (5, 5) を通って上下に伸びる弧。
        let (pm, stats) = huge(-0.001, 0.001);
        assert_eq!(stats.drawn, 1);
        assert!(upper(&pm) && lower(&pm));
        // 0 をまたぐ書き方（359.999° → 0.001°）でも同じ。
        let (pm, _) = huge(359.999, 0.001);
        assert!(upper(&pm) && lower(&pm));
        // (5, 5) で終わる弧: 上半分には描かない。
        let (pm, _) = huge(-0.001, 0.0);
        assert!(lower(&pm) && none(&pm, 1..5), "終点を越えて描いている");
        // (5, 5) から始まる弧: 下半分には描かない。
        let (pm, _) = huge(0.0, 0.001);
        assert!(upper(&pm) && none(&pm, 6..10), "始点より前に描いている");

        // 範囲の外の弧は、書かない。
        let away = Geometry::Arc(Arc::new(
            center,
            r,
            180.0_f64.to_radians(),
            270.0_f64.to_radians(),
        ));
        let (svg, stats) = svg_of(&doc_with(vec![on_zero(away)]), &fit10(), Background::Dark);
        assert_eq!(stats.drawn, 0, "{svg}");
    }

    /// 書いた結果の大きさ（上限なしで書く）。
    fn written_len(doc: &Document, fit: &Fit) -> usize {
        draw(doc, TAG, fit, Background::Dark, TEST_MAX_BYTES)
            .unwrap()
            .0
            .len()
    }

    /// 上限: ちょうどなら通り、1 バイト超えれば拒む。拒んでも図面は変わらない。
    #[test]
    fn size_limit_is_exact_and_explains_what_to_do() {
        let doc = doc_with(
            (0..50)
                .map(|i| on_zero(line(0.0, f64::from(i) * 0.1, 9.0, 3.0)))
                .collect(),
        );
        let fit = fit10();
        let size = written_len(&doc, &fit);
        let revision = doc.revision();
        assert!(draw(&doc, TAG, &fit, Background::Dark, size).is_ok());
        let e = draw(&doc, TAG, &fit, Background::Dark, size - 1).unwrap_err();
        assert!(
            e.contains("SVG") && e.contains("上限") && e.contains("region"),
            "{e}"
        );
        assert!(
            !e.contains("width"),
            "SVG の大きさは width / height に依らない: {e}"
        );
        assert_eq!(doc.revision(), revision);
    }

    /// 頂点が数百万のポリライン 1 本でも、上限を超えたところで書くのをやめる
    /// （書き終えてから数えるのではない）。
    #[test]
    fn huge_polyline_stops_being_written_at_the_limit() {
        // 画像の中で上下に振れる 300 万頂点。
        let vertices: Vec<Point2> = (0..3_000_000_u32)
            .map(|i| Point2::new(f64::from(i % 10), f64::from(i % 7) + 1.0))
            .collect();
        let doc = doc_with(vec![on_zero(Geometry::Polyline(Polyline::new(
            vertices, false,
        )))]);
        let limit = 100_000;
        let mut out = String::new();
        let e = write_svg(&mut out, &doc, TAG, &fit10(), Background::Dark, limit).unwrap_err();
        assert!(e.contains("上限") && e.contains("region"), "{e}");
        // 上限を超えた時点で止まる: 数百万頂点ぶん（数十 MB）を書いていない。
        assert!(out.len() < limit + 200, "{} バイトまで書いた", out.len());

        // 円弧の区間でも同じ（優弧は 3 つの `A` に分かれるので、区間 1 つぶんは少し長い）。
        let vertices = (0..100_000_u32)
            .map(|i| PolyVertex::new(Point2::new(f64::from(i % 10), f64::from(i % 7) + 1.0), 3.0))
            .collect();
        let doc = doc_with(vec![on_zero(Geometry::Polyline(Polyline::with_bulges(
            vertices, false,
        )))]);
        let mut out = String::new();
        write_svg(&mut out, &doc, TAG, &fit10(), Background::Dark, limit).unwrap_err();
        assert!(out.len() < limit + 300, "{} バイトまで書いた", out.len());
    }

    /// 展開すると大量になるインスタンスも、上限で止まる。
    #[test]
    fn many_geometries_stop_at_the_limit() {
        let doc = doc_with(
            (0..5000)
                .map(|_| on_zero(line(0.0, 1.0, 9.0, 3.0)))
                .collect(),
        );
        let mut out = String::new();
        let e = write_svg(&mut out, &doc, TAG, &fit10(), Background::Dark, 10_000).unwrap_err();
        assert!(e.contains("上限"), "{e}");
        assert!(out.len() < 10_000 + 300, "{} バイト", out.len());
    }

    /// 中身の多いインスタンスを多数置いた図面は、**インスタンスを展開する途中でも**上限で止まる
    /// （図形ごとの検査だけだと、上限を超えるのはインスタンスを 1 つ書き終えてから。中身 2000 本なら数百 KB 書き過ぎる）。
    #[test]
    fn instances_stop_being_expanded_at_the_limit() {
        let mut doc = Document::new();
        let contents: Vec<Entity> = (0..2000_u32)
            .map(|i| on_zero(line(0.0, f64::from(i % 9) + 0.5, 9.0, 3.0)))
            .collect();
        doc.apply(Box::new(DefineComponent::new(
            "DEF",
            "密",
            Point2::ORIGIN,
            contents,
        )))
        .unwrap();
        let def = doc.definitions().by_name("密").unwrap();
        for _ in 0..20 {
            doc.apply(Box::new(InsertInstance::new(
                "INSERT",
                def,
                Placement::at(Point2::ORIGIN),
                LayerId::ZERO,
            )))
            .unwrap();
        }
        // インスタンス 1 個ぶん（中身 2000 本）の SVG の大きさ。
        let one = {
            let mut single = String::new();
            let _ = write_svg(
                &mut single,
                &doc,
                TAG,
                &fit10(),
                Background::Dark,
                usize::MAX,
            );
            single.len() / 20
        };
        let limit = 10_000;
        assert!(
            one > limit,
            "インスタンス 1 個が上限より大きいこと（{one}）"
        );
        let mut out = String::new();
        let e = write_svg(&mut out, &doc, TAG, &fit10(), Background::Dark, limit).unwrap_err();
        assert!(e.contains("上限") && e.contains("region"), "{e}");
        // 上限 + 要素 1 つぶんで止まる（インスタンス 1 個ぶんも書き過ぎない）。
        assert!(
            out.len() < limit + 300,
            "{} バイトまで書いた（インスタンス 1 個は {one} バイト）",
            out.len()
        );
    }

    /// 表示範囲が円の内側に丸ごと入るとき、円周は 1 本も見えない: 書かず、「描いた」にも数えない。
    #[test]
    fn circle_around_the_view_is_not_drawn_or_counted() {
        let around = |r: f64| Geometry::Circle(Circle::new(Point2::new(5.0, 5.0), r));
        // 範囲（0..10、線幅ぶん広げて 0.15）の角までの距離は約 7.28。
        for (r, drawn) in [(1.0, 1), (7.0, 1), (7.5, 0), (1.0e3, 0), (5.0e3, 0)] {
            let (svg, stats) = svg_of(
                &doc_with(vec![on_zero(around(r))]),
                &fit10(),
                Background::Dark,
            );
            assert_eq!(stats.drawn, drawn, "r={r}\n{svg}");
            assert_eq!(stats.outside_view, 1 - drawn, "r={r}");
            assert_eq!(elements(&svg).len(), drawn, "r={r}");
        }
        // 1e5 px（= 1e4 単位）を超える巨大な円（折れ線にする側）も数えない。
        let (_, stats) = svg_of(
            &doc_with(vec![on_zero(around(2.0e4))]),
            &fit10(),
            Background::Dark,
        );
        assert_eq!((stats.drawn, stats.outside_view), (0, 1));
        // 円周が範囲を横切る位置に中心がある巨大な円は、これまでどおり描く。
        let far = Geometry::Circle(Circle::new(Point2::new(5.0 - 2.0e4, 5.0), 2.0e4));
        let (_, stats) = svg_of(&doc_with(vec![on_zero(far)]), &fit10(), Background::Dark);
        assert_eq!(stats.drawn, 1);
    }

    #[test]
    fn arc_around_the_view_is_not_counted() {
        let (svg, stats) = svg_of(
            &doc_with(vec![on_zero(arc(5.0, 5.0, 500.0, 0.0, 90.0))]),
            &fit10(),
            Background::Dark,
        );
        assert_eq!((stats.drawn, stats.outside_view), (0, 1), "{svg}");
        assert!(elements(&svg).is_empty());
    }

    #[test]
    fn ring_touches_covers_inside_crossing_and_outside() {
        let rect = region(0.0, 0.0, 10.0, 10.0);
        let c = Point2::new(5.0, 5.0);
        assert!(ring_touches(c, 3.0, rect)); // 内側の円（範囲に収まる）
        assert!(ring_touches(c, 6.0, rect)); // 辺を横切る
        assert!(!ring_touches(c, 8.0, rect)); // 範囲を囲む
        let outside = Point2::new(30.0, 5.0);
        assert!(!ring_touches(outside, 10.0, rect)); // 離れている
        assert!(ring_touches(outside, 25.0, rect)); // 範囲を横切る
        assert!(!ring_touches(outside, 40.0, rect)); // 範囲を囲む
    }

    #[test]
    fn numbers_are_short_and_never_negative_zero() {
        assert_eq!(num(0.0), "0");
        assert_eq!(num(-0.0), "0");
        assert_eq!(num(-0.0001), "0");
        assert_eq!(num(12.5), "12.5");
        assert_eq!(num(3.0), "3");
        assert_eq!(num(1.23456), "1.235");
        assert_eq!(num(-7.25), "-7.25");
        assert_eq!(num(100.0), "100");
    }
}
