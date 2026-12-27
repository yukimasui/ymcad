//! 塗り（ハッチング）。輪で囲んだ所を、1 色か線の模様で埋める図形（ADR-0062）。

use super::fill::{self, Rows, Triangle};
use super::tolerance::{eq_len, is_zero_len};
use super::{Aabb, Line, Point2, Polyline, Vec2};
use crate::error::{CadError, Result};

/// 模様の線をこれより多くは作らない。画面では薄い塗りにし、分解や書き出しでは断る。
pub const MAX_PATTERN_LINES: usize = 200_000;
/// 模様の線を作るときに見る、輪の区間・またぐ所・破線の要素の数の上限（どの束のものも合わせて）。
///
/// 線にならないすき間や、輪にかからない束は、線の数の上限では止まらない。
const MAX_PATTERN_STEPS: usize = 5_000_000;

/// 塗り。
#[derive(Clone, Debug, PartialEq)]
pub struct Hatch {
    /// 輪。閉じた形（円弧つきでもよい）。重なりは偶奇で決め、輪の中の輪は穴になる。
    pub loops: Vec<Polyline>,
    /// 塗り方。
    pub fill: HatchFill,
}

/// 塗り方。
#[derive(Clone, Debug, PartialEq)]
pub enum HatchFill {
    /// 1 色で塗りつぶす。
    Solid,
    /// 平行線の束を重ねた模様。
    Lines(Vec<HatchLine>),
}

impl HatchFill {
    /// 模様の数がどれも有限か。
    pub(crate) fn is_finite(&self) -> bool {
        match self {
            Self::Solid => true,
            Self::Lines(lines) => lines.iter().all(HatchLine::is_finite),
        }
    }
}

/// 模様の、平行線の束 1 つ。座標も長さも図面のもの。
#[derive(Clone, Debug, PartialEq)]
pub struct HatchLine {
    /// 線の向き [rad]。
    pub angle: f64,
    /// 線の 1 本が通る点。破線はここから始まる。
    pub base: Point2,
    /// 隣の線への移動。線の向きの成分は、破線のずれになる（れんが積みの目地など）。
    pub offset: Vec2,
    /// 破線。正 = 線、負 = すき間、0 = 点。空なら実線。
    pub dashes: Vec<f64>,
}

impl HatchLine {
    /// `base` を通る、間隔 `spacing` の実線の束。
    #[must_use]
    pub fn parallel(base: Point2, angle: f64, spacing: f64) -> Self {
        Self {
            angle,
            base,
            offset: Vec2::from_angle(angle).perp() * spacing,
            dashes: Vec::new(),
        }
    }

    /// 隣の線との間隔。
    #[must_use]
    pub fn spacing(&self) -> f64 {
        self.step().abs()
    }

    /// 向きつきの間隔（線の向きの左が正）。
    fn step(&self) -> f64 {
        self.offset.dot(Vec2::from_angle(self.angle).perp())
    }

    /// 数がどれも有限か。
    fn is_finite(&self) -> bool {
        let period: f64 = self.dashes.iter().map(|d| d.abs()).sum();
        let Point2 { x, y } = self.base;
        let numbers = [
            self.angle,
            x,
            y,
            self.offset.x,
            self.offset.y,
            self.step(),
            period,
        ];
        numbers.into_iter().all(f64::is_finite)
    }

    /// 描ける値か。
    pub(crate) fn is_usable(&self) -> bool {
        let period: f64 = self.dashes.iter().map(|d| d.abs()).sum();
        self.is_finite()
            && self.step() != 0.0
            && (self.dashes.is_empty() || period > 0.0 && self.dashes.iter().any(|d| *d >= 0.0))
    }

    /// 点・向き・長さの倍率をまとめて写す。
    fn mapped(
        &self,
        point: impl Fn(Point2) -> Point2,
        angle: f64,
        offset: Vec2,
        factor: f64,
    ) -> Self {
        Self {
            angle,
            base: point(self.base),
            offset,
            dashes: self.dashes.iter().map(|d| d * factor).collect(),
        }
    }

    fn rotated(&self, center: Point2, angle: f64) -> Self {
        self.mapped(
            |p| center + (p - center).rotated(angle),
            self.angle + angle,
            self.offset.rotated(angle),
            1.0,
        )
    }

    fn scaled(&self, center: Point2, factor: f64) -> Self {
        // 負の倍率は 180 度の回転。線の向きも逆になる（破線の並ぶ向きに出る）。
        let turn = if factor < 0.0 {
            std::f64::consts::PI
        } else {
            0.0
        };
        self.mapped(
            |p| center + (p - center) * factor,
            self.angle + turn,
            self.offset * factor,
            factor.abs(),
        )
    }
}

impl Hatch {
    /// 塗りを作る。
    ///
    /// # Errors
    ///
    /// [`Self::validate`] に通らない場合。
    pub fn new(loops: Vec<Polyline>, fill: HatchFill) -> Result<Self> {
        let hatch = Self { loops, fill };
        hatch.validate()?;
        Ok(hatch)
    }

    /// 新しく作ってよい塗りか。[`Self::validate_values`] に加えて、面積の無い輪を断る。
    ///
    /// # Errors
    ///
    /// 使えない形の輪か、使えない模様がある場合。
    pub fn validate(&self) -> Result<()> {
        self.validate_values()?;
        if self.loops.iter().any(is_flat) {
            return Err(CadError::DegenerateGeometry("塗りの輪に面積がありません"));
        }
        Ok(())
    }

    /// 図面に残せる塗りか。伸ばして潰れた輪は、長さ 0 の線分と同じく残せる。
    ///
    /// # Errors
    ///
    /// 輪が無い、輪が開いている、頂点が足りない、数が有限でない、模様の線の間隔が 0 などの場合。
    pub fn validate_values(&self) -> Result<()> {
        use CadError::DegenerateGeometry;
        if self.loops.is_empty() {
            return Err(DegenerateGeometry("塗りに輪がありません"));
        }
        for l in &self.loops {
            if !l.closed {
                return Err(DegenerateGeometry("塗りの輪が閉じていません"));
            }
            if !l.can_close() {
                return Err(DegenerateGeometry("塗りの輪の頂点が足りません"));
            }
            let is_finite = l
                .vertices
                .iter()
                .all(|v| v.point.x.is_finite() && v.point.y.is_finite() && v.bulge.is_finite());
            let Aabb { min, max } = l.bbox();
            let size = max - min;
            if !is_finite || !(size.x * size.y).is_finite() || !l.length().is_finite() {
                return Err(DegenerateGeometry("塗りの輪の数が使えません"));
            }
        }
        if let HatchFill::Lines(lines) = &self.fill {
            if lines.is_empty() || !lines.iter().all(HatchLine::is_usable) {
                return Err(DegenerateGeometry("塗りの模様の線が使えません"));
            }
        }
        Ok(())
    }

    /// 境界ボックス。
    #[must_use]
    pub fn bbox(&self) -> Aabb {
        fill::bounds_of(&self.loops)
    }

    /// 点との距離。塗った所の中では 0。
    #[must_use]
    pub fn dist_to(&self, p: Point2) -> f64 {
        if self.is_inside(p) {
            0.0
        } else {
            self.dist_to_edge(p)
        }
    }

    /// 輪の線までの距離。
    #[must_use]
    pub fn dist_to_edge(&self, p: Point2) -> f64 {
        let distances = self.loops.iter().map(|l| l.dist_to(p));
        distances.fold(f64::INFINITY, f64::min)
    }

    /// 点が塗った所の中にあるか。
    #[must_use]
    pub fn is_inside(&self, p: Point2) -> bool {
        self.bbox().contains(p) && fill::is_inside(&self.loops, p)
    }

    /// 塗った所の面積。輪が複雑すぎて計算できなければ `None`（[`fill::trapezoids`]）。
    #[must_use]
    pub fn area(&self) -> Option<f64> {
        fill::area(&self.loops)
    }

    /// 輪の長さの合計（穴の縁も入る）。
    #[must_use]
    pub fn perimeter(&self) -> f64 {
        fill::perimeter(&self.loops)
    }

    /// 塗る所の三角形（[`fill::triangles`]）。
    #[must_use]
    pub fn triangles(&self, max_sagitta: f64) -> Option<Vec<Triangle>> {
        fill::triangles(&self.loops, max_sagitta)
    }

    /// 模様の線。塗りつぶしなら空。点は長さ 0 の線になる。
    ///
    /// [`MAX_PATTERN_LINES`] 本を超えるほど細かいときと、作るのに手間がかかりすぎるときは `None`。
    #[must_use]
    pub fn pattern_lines(&self) -> Option<Vec<Line>> {
        self.pattern_lines_in(self.bbox())
    }

    /// [`Self::pattern_lines`] のうち、`area` にかかる線だけ。大きな塗りの一部を拡大して見るときに使う。
    ///
    /// 線は `area` の少し外まで伸びていることがある。
    #[must_use]
    pub fn pattern_lines_in(&self, area: Aabb) -> Option<Vec<Line>> {
        let HatchFill::Lines(families) = &self.fill else {
            return Some(Vec::new());
        };
        let mut out = Vec::new();
        let mut steps_left = MAX_PATTERN_STEPS;
        for family in families {
            family.lines_in(&self.loops, area, &mut out, &mut steps_left)?;
        }
        Some(out)
    }

    /// 面で塗るときの濃さ \[%\]。`line_width` は、模様の線の太さを図面の長さにしたもの。
    ///
    /// 塗りつぶしは 50。模様は、線で描いたときに線が占める割合に合わせて 25〜50。線から面に切り替わる所で、
    /// 濃さが急に変わらない。
    #[must_use]
    pub fn face_percent(&self, line_width: f64) -> u8 {
        const PALEST: u8 = 25;
        const SOLID: u8 = 50;
        let Some(share) = self.line_share(line_width) else {
            return SOLID;
        };
        let covered = 100.0 * share;
        let fitting = (PALEST..=SOLID).rev().find(|p| f64::from(*p) <= covered);
        fitting.unwrap_or(PALEST)
    }

    /// 太さ `line_width` の線で描いたとき、模様の線が占める割合（重なりは引かないので、1 を超えることがある）。
    /// 塗りつぶしなら `None`。
    #[must_use]
    pub fn line_share(&self, line_width: f64) -> Option<f64> {
        let HatchFill::Lines(lines) = &self.fill else {
            return None;
        };
        let share = |l: &HatchLine| {
            let period: f64 = l.dashes.iter().map(|d| d.abs()).sum();
            // 点も、線の太さの分だけは見える。
            let marks = l.dashes.iter().filter(|d| **d >= 0.0);
            let drawn: f64 = marks.map(|d| d.max(line_width)).sum();
            let along = if l.dashes.is_empty() {
                1.0
            } else {
                (drawn / period).min(1.0)
            };
            line_width / l.spacing() * along
        };
        Some(lines.iter().map(share).sum())
    }

    /// 模様の、いちばん狭い繰り返し（線の間隔か、破線の 1 回り）。塗りつぶしなら `None`。
    ///
    /// 画面でこれが数 px より細かいと、線に見えない。
    #[must_use]
    pub fn min_spacing(&self) -> Option<f64> {
        let HatchFill::Lines(lines) = &self.fill else {
            return None;
        };
        let period = |l: &HatchLine| {
            let length = l.dashes.iter().map(|d| d.abs()).sum();
            (!l.dashes.is_empty()).then_some(length)
        };
        let repeats = lines.iter().flat_map(|l| [Some(l.spacing()), period(l)]);
        repeats.flatten().reduce(f64::min)
    }

    /// 模様の角度と間隔（先頭の線の束のもの）。塗りつぶしなら `None`。
    #[must_use]
    pub fn pattern(&self) -> Option<(f64, f64)> {
        let first = self.first_line()?;
        Some((first.angle, first.spacing()))
    }

    /// 先頭の線の束の角度が `angle` になるように、模様全体を回す。塗りつぶしはそのまま。
    #[must_use]
    pub fn with_pattern_angle(&self, angle: f64) -> Self {
        let Some(first) = self.first_line() else {
            return self.clone();
        };
        let (pivot, turn) = (first.base, angle - first.angle);
        self.map_lines(|l| l.rotated(pivot, turn))
    }

    /// 先頭の線の束の間隔が `spacing` になるように、模様全体の大きさを変える。塗りつぶしはそのまま。
    #[must_use]
    pub fn with_pattern_spacing(&self, spacing: f64) -> Self {
        let Some(first) = self.first_line() else {
            return self.clone();
        };
        let (pivot, factor) = (first.base, spacing / first.spacing());
        self.map_lines(|l| l.scaled(pivot, factor))
    }

    fn first_line(&self) -> Option<&HatchLine> {
        match &self.fill {
            HatchFill::Solid => None,
            HatchFill::Lines(lines) => lines.first(),
        }
    }

    fn map_lines(&self, f: impl Fn(&HatchLine) -> HatchLine) -> Self {
        Self {
            loops: self.loops.clone(),
            fill: match &self.fill {
                HatchFill::Solid => HatchFill::Solid,
                HatchFill::Lines(lines) => HatchFill::Lines(lines.iter().map(f).collect()),
            },
        }
    }

    fn mapped(
        &self,
        point: impl Fn(Point2) -> Point2,
        line: impl Fn(&HatchLine) -> HatchLine,
    ) -> Self {
        let mut moved = self.map_lines(line);
        moved.loops = self.loops.iter().map(|l| l.map_points(&point)).collect();
        moved
    }

    /// 平行移動。
    #[must_use]
    pub fn translated(&self, v: Vec2) -> Self {
        self.mapped(|p| p + v, |l| l.mapped(|p| p + v, l.angle, l.offset, 1.0))
    }

    /// `center` を中心に `angle` [rad] 回す。
    #[must_use]
    pub fn rotated(&self, center: Point2, angle: f64) -> Self {
        self.mapped(
            |p| center + (p - center).rotated(angle),
            |l| l.rotated(center, angle),
        )
    }

    /// `center` を中心に `factor` 倍する。模様の間隔も変わる。
    #[must_use]
    pub fn scaled(&self, center: Point2, factor: f64) -> Self {
        self.mapped(
            |p| center + (p - center) * factor,
            |l| l.scaled(center, factor),
        )
    }

    /// 鏡像。`reflect` は点の鏡映、`axis_angle` は軸の角度 [rad]。
    pub(crate) fn mirrored(&self, reflect: impl Fn(Point2) -> Point2, axis_angle: f64) -> Self {
        let turned = |v: Vec2| {
            let v = v.rotated(-axis_angle);
            Vec2::new(v.x, -v.y).rotated(axis_angle)
        };
        let mut moved = self.map_lines(|l| {
            let angle = 2.0 * axis_angle - l.angle;
            l.mapped(&reflect, angle, turned(l.offset), 1.0)
        });
        moved.loops = self.loops.iter().map(|l| l.reflected(&reflect)).collect();
        moved
    }

    /// `is_moved` の頂点だけを `delta` 動かす。模様は動かさない（全部の頂点が動くときは、模様も一緒に移す）。
    #[must_use]
    pub fn stretched(&self, is_moved: impl Fn(Point2) -> bool, delta: Vec2) -> Self {
        if self.loops.iter().flat_map(Polyline::points).all(&is_moved) {
            return self.translated(delta);
        }
        self.mapped(
            |p| if is_moved(p) { p + delta } else { p },
            HatchLine::clone,
        )
    }
}

/// 輪が 1 本の線に潰れていて、塗る所が無いか。
fn is_flat(l: &Polyline) -> bool {
    let bounds = l.bbox();
    let extent = bounds.width().max(bounds.height());
    // 面積を、同じ長さの帯の幅に直して比べる（[`Polyline::centroid`] と同じ）。
    let is_nothing = |area: f64| is_zero_len(extent) || eq_len(extent + area / extent, extent);
    // 8 の字は、向きつきの面積が打ち消し合っても塗る所がある。
    is_nothing(l.area().abs()) && fill::area(std::slice::from_ref(l)).is_some_and(is_nothing)
}

impl HatchLine {
    /// 輪の中の、`area` にかかる線を `out` へ足す。全部で [`MAX_PATTERN_LINES`] を超えるか、
    /// `steps_left`（[`MAX_PATTERN_STEPS`]）を使い切ったら `None`。
    fn lines_in(
        &self,
        loops: &[Polyline],
        area: Aabb,
        out: &mut Vec<Line>,
        steps_left: &mut usize,
    ) -> Option<()> {
        let mut spend = |steps: usize| {
            *steps_left = steps_left.checked_sub(steps)?;
            Some(())
        };
        spend(1 + loops.iter().map(|l| l.vertices.len()).sum::<usize>())?;
        let along = Vec2::from_angle(self.angle);
        let rows = Rows {
            base: self.base,
            along,
            step: self.step(),
        };
        let corners = [
            area.min,
            area.max,
            Point2::new(area.min.x, area.max.y),
            Point2::new(area.max.x, area.min.y),
        ];
        let range = |f: &dyn Fn(Point2) -> f64| {
            corners
                .iter()
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), p| {
                    (low.min(f(*p)), high.max(f(*p)))
                })
        };
        let seen_rows = range(&|p| rows.row_of(p));
        let seen = range(&|p| (p - self.base).dot(along));
        // 1 本の直線の上に、線は 1 本ではないことがある。交点の数の半分が、実線のときの本数。
        let crossings = rows.crossings(loops, seen_rows, 2 * MAX_PATTERN_LINES)?;
        spend(crossings.len())?;
        let up = along.perp();
        let shift = self.offset.dot(along);
        let period: f64 = self.dashes.iter().map(|d| d.abs()).sum();
        for [enter, leave] in crossings.as_chunks().0 {
            let row = enter.row;
            let (from, to) = (enter.at.max(seen.0), leave.at.min(seen.1));
            // 輪の縁や角で誤差だけ残ったかけらは、点に見える。
            if from >= to || is_zero_len(to - from) {
                continue;
            }
            let origin = self.base + up * (row * rows.step);
            let mut push = |from: f64, to: f64| {
                out.push(Line::new(origin + along * from, origin + along * to));
                (out.len() <= MAX_PATTERN_LINES).then_some(())
            };
            if self.dashes.is_empty() {
                push(from, to)?;
                continue;
            }
            // この線の破線の始まり。隣の線へ移るごとに `shift` ずれる。
            let phase = row * shift;
            let mut turn = ((from - phase) / period).floor();
            // 数えられないほど細かい破線は、足しても進まない。
            if turn + 1.0 <= turn {
                return None;
            }
            loop {
                spend(self.dashes.len())?;
                let mut at = phase + turn * period;
                if at > to {
                    break;
                }
                for dash in &self.dashes {
                    let end = at + dash.abs();
                    if *dash == 0.0 {
                        if at >= from && at <= to {
                            push(at, at)?;
                        }
                    } else if *dash > 0.0 {
                        let (a, b) = (at.max(from), end.min(to));
                        if a < b && !is_zero_len(b - a) {
                            push(a, b)?;
                        }
                    }
                    at = end;
                }
                turn += 1.0;
            }
        }
        Some(())
    }
}

#[cfg(test)]
mod tests;
