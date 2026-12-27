//! 塗りの模様の表（Issue #127 段階 2、ADR-0062）。
//!
//! 図形は模様の名前を持たず、線の束だけを持つ。ここは、絵で選べる模様を線の束にする表と、図形の線の束から
//! どの模様かを見分ける所。見本の絵も、同じ線の束を小さく塗ったもの（`render::draw_hatch_sample`）。

use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, PI};

use cad_core::geom::tolerance::{eq_angle, eq_len};
use cad_core::geom::{Hatch, HatchFill, HatchLine, Point2, Vec2};

/// 絵で選べる模様。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HatchPattern {
    Solid,
    #[default]
    Slant,
    Triple,
    Diamond,
    Grid,
    Rows,
    Dashes,
    Dots,
    Bricks,
    Wood,
    Insulation,
    Gravel,
}

impl HatchPattern {
    /// 並べる順。
    pub const ALL: [Self; 12] = [
        Self::Solid,
        Self::Slant,
        Self::Triple,
        Self::Diamond,
        Self::Grid,
        Self::Rows,
        Self::Dashes,
        Self::Dots,
        Self::Bricks,
        Self::Wood,
        Self::Insulation,
        Self::Gravel,
    ];

    /// 画面に出す名前。
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Solid => "塗りつぶし",
            Self::Slant => "斜線",
            Self::Triple => "三本斜線",
            Self::Diamond => "斜め格子",
            Self::Grid => "格子",
            Self::Rows => "横線",
            Self::Dashes => "破線",
            Self::Dots => "点",
            Self::Bricks => "れんが",
            Self::Wood => "木目",
            Self::Insulation => "断熱材",
            Self::Gravel => "砂利",
        }
    }

    /// 間隔のはじめの値と、見本の絵での間隔 [px]。1 回りの中の線が多い模様ほど広くする。
    #[must_use]
    pub fn spacing_px(self) -> f64 {
        match self {
            Self::Solid | Self::Slant | Self::Diamond | Self::Grid | Self::Rows => 8.0,
            Self::Dashes | Self::Dots | Self::Bricks => 8.0,
            Self::Wood => 12.0,
            Self::Insulation => 14.0,
            Self::Triple => 20.0,
            Self::Gravel => 28.0,
        }
    }

    /// 先頭の線の束の間隔を 1 としたときの線の束。
    fn unit_lines(self) -> Vec<HatchLine> {
        let line = |angle, x, y| HatchLine::parallel(Point2::new(x, y), angle, 1.0);
        let rows = |x, y, shift, dashes: &[f64]| HatchLine {
            offset: Vec2::new(shift, 1.0),
            dashes: dashes.to_vec(),
            ..line(0.0, x, y)
        };
        match self {
            Self::Solid => Vec::new(),
            Self::Slant => vec![line(FRAC_PI_4, 0.0, 0.0)],
            Self::Triple => [0.0, 0.2, 0.4]
                .map(|x| line(FRAC_PI_4, x * std::f64::consts::SQRT_2, 0.0))
                .to_vec(),
            Self::Diamond => vec![
                line(FRAC_PI_4, 0.0, 0.0),
                line(FRAC_PI_4 + FRAC_PI_2, 0.0, 0.0),
            ],
            Self::Grid => vec![line(0.0, 0.0, 0.0), line(FRAC_PI_2, 0.0, 0.0)],
            Self::Rows => vec![line(0.0, 0.0, 0.0)],
            Self::Dashes => vec![rows(0.0, 0.0, 1.0, &[1.25, -0.75])],
            Self::Dots => vec![rows(0.0, 0.0, 0.5, &[0.0, -1.0])],
            Self::Bricks => {
                // 縦の目地は、半分ずれるごとに 1 段上がる。
                let upright = HatchLine {
                    offset: Vec2::new(-1.25, 1.0),
                    dashes: vec![1.0, -1.0],
                    ..line(FRAC_PI_2, 0.0, 0.0)
                };
                vec![line(0.0, 0.0, 0.0), upright]
            }
            Self::Wood => vec![
                line(0.0, 0.0, 0.0),
                rows(0.0, 0.3, 1.7, &[3.4, -0.9]),
                rows(1.4, 0.55, 2.3, &[1.6, -2.9]),
                rows(0.6, 0.8, 1.2, &[2.6, -1.4]),
            ],
            Self::Insulation => {
                // 横線の間を行き来する線。1 段ごとに同じ所から始まる。
                let half = 0.6;
                let zigzag = |x, rise: f64| {
                    let along = Vec2::new(half, rise);
                    HatchLine {
                        angle: along.angle(),
                        base: Point2::new(x, 0.0),
                        offset: Vec2::new(0.0, 1.0),
                        dashes: vec![along.len(), -along.len()],
                    }
                };
                let mut down = zigzag(half, -1.0);
                down.base.y = 1.0;
                vec![line(0.0, 0.0, 0.0), zigzag(0.0, 1.0), down]
            }
            Self::Gravel => STONES.iter().flat_map(|stone| stone_edges(stone)).collect(),
        }
    }

    /// 線の束の数。
    fn line_count(self) -> usize {
        match self {
            Self::Solid => 0,
            Self::Slant | Self::Rows | Self::Dashes | Self::Dots => 1,
            Self::Diamond | Self::Grid | Self::Bricks => 2,
            Self::Triple | Self::Insulation => 3,
            Self::Wood => 4,
            Self::Gravel => STONES.iter().map(|stone| stone.len()).sum(),
        }
    }

    /// 線の束。`angle` は先頭の束の角度、`spacing` はその間隔。
    #[must_use]
    pub fn fill(self, angle: f64, spacing: f64) -> HatchFill {
        if self == Self::Solid {
            return HatchFill::Solid;
        }
        let unit = Hatch {
            loops: Vec::new(),
            fill: HatchFill::Lines(self.unit_lines()),
        };
        let sized = unit.with_pattern_spacing(spacing);
        sized.with_pattern_angle(angle).fill
    }

    /// 選んだときの角度 [rad]。
    #[must_use]
    pub fn first_angle(self) -> f64 {
        match self {
            Self::Slant | Self::Triple | Self::Diamond => FRAC_PI_4,
            _ => 0.0,
        }
    }

    /// `hatch` がどの模様か。角度と間隔は問わない。表に無い模様（ほかのソフトのものなど）は `None`。
    #[must_use]
    pub fn of(hatch: &Hatch) -> Option<Self> {
        let HatchFill::Lines(lines) = &hatch.fill else {
            return Some(Self::Solid);
        };
        let (angle, spacing) = hatch.pattern()?;
        let is_same = |pattern: &Self| {
            // 束を作るのは、数の合うものだけにする。
            if pattern.line_count() != lines.len() {
                return false;
            }
            let HatchFill::Lines(known) = pattern.fill(angle, spacing) else {
                return false;
            };
            let is_same = |turn: fn(f64, f64) -> f64| {
                let mut pairs = known.iter().zip(lines);
                pairs.all(|(a, b)| is_alike(a, turn(a.angle, angle), b))
            };
            // 裏返すと、先頭の束から見た向きが逆になる（断熱材・砂利は、裏返しと元が重ならない）。
            is_same(|a, _| a) || is_same(|a, first| 2.0 * first - a)
        };
        // 斜線と横線、斜め格子と格子は、向きだけが違う。絵のとおりか、直角に回したものを選ぶ。
        let is_upright = |pattern: &Self| {
            let first = pattern.first_angle();
            is_parallel(first, angle) || is_parallel(first + FRAC_PI_2, angle)
        };
        let mut same = Self::ALL.into_iter().filter(is_same);
        let first = same.next()?;
        Some(
            same.find(is_upright)
                .filter(|_| !is_upright(&first))
                .unwrap_or(first),
        )
    }

    /// `hatch` の模様を、この模様に差し替えたもの。間隔は、見た目の細かさが同じくらいになる値。
    ///
    /// 角度は、絵のとおりの向きにする。模様の始まりは図面の原点で、隣の塗りと目地がそろう。
    #[must_use]
    pub fn replacing(self, hatch: &Hatch, px_len: f64) -> Hatch {
        let before = Self::of(hatch).unwrap_or(Self::Slant);
        let spacing = match hatch.pattern() {
            Some((_, spacing)) => self.spacing_after(before, spacing),
            None => first_spacing(self, px_len),
        };
        Hatch {
            loops: hatch.loops.clone(),
            fill: self.fill(self.first_angle(), spacing),
        }
    }

    /// 模様 `before` の間隔 `spacing` から、この模様に変えたときの間隔。
    #[must_use]
    pub fn spacing_after(self, before: Self, spacing: f64) -> f64 {
        let ratio = self.spacing_px() / before.spacing_px();
        if eq_len(ratio, 1.0) {
            return spacing;
        }
        round_near(spacing * ratio)
    }
}

/// 間隔を決めたことが無いときの値。いまの表示で [`HatchPattern::spacing_px`] くらいに見える、切りのよい値。
#[must_use]
pub fn first_spacing(pattern: HatchPattern, px_len: f64) -> f64 {
    round_near(pattern.spacing_px() * px_len)
}

fn round_near(want: f64) -> f64 {
    crate::tools::text::round_near(want, &[1.0, 1.5, 2.0, 3.0, 5.0, 10.0])
}

fn is_parallel(a: f64, b: f64) -> bool {
    eq_angle(b - a, 0.0) || eq_angle(b - a, PI)
}

/// 角度と間隔をそろえた 2 つの束が、同じ模様のものか。`angle` … `a` の角度とみなす向き。
///
/// 始まりの点は見ない（動かした塗りも同じ模様）。線の向きは、裏返しと半回転を同じとみなす。
fn is_alike(a: &HatchLine, angle: f64, b: &HatchLine) -> bool {
    let is_same_dash = |(a, b): (&f64, &f64)| eq_len(*a, *b);
    is_parallel(angle, b.angle)
        && eq_len(a.spacing(), b.spacing())
        && a.dashes.len() == b.dashes.len()
        && a.dashes.iter().zip(&b.dashes).all(is_same_dash)
}

/// 砂利の石の角。1 回りを 10 とした目盛り。
///
/// 模様の線の束は、向きが小さな整数の比でないと、隣の回りの線と重ならない。角はそうなるように選んである。
/// 先頭の辺（水平）の間隔が、模様の間隔になる。
const STONES: [&[(i32, i32)]; 4] = [
    &[(1, 1), (4, 1), (5, 3), (3, 5), (1, 4)],
    &[(6, 5), (8, 4), (9, 6), (7, 8), (6, 7)],
    &[(7, 1), (9, 1), (9, 2), (8, 3)],
    &[(2, 7), (4, 7), (3, 9), (1, 8)],
];
const STONE_GRID: f64 = 10.0;

/// 石 1 つの辺を、縦横に 1 ずつ繰り返す線の束にする。
fn stone_edges(corners: &[(i32, i32)]) -> Vec<HatchLine> {
    let ends = corners.iter().zip(corners.iter().cycle().skip(1));
    let edges = ends.map(|(&(x0, y0), &(x1, y1))| {
        let (dx, dy) = (x1 - x0, y1 - y0);
        let g = greatest_divisor(dx, dy);
        let (m, n) = (dx / g, dy / g);
        // 隣の線へは、格子の点のうち、辺の向きからいちばん近い線の上のものへ移る。
        let near = (-9..=9).flat_map(|u| (-9..=9).map(move |v| (u, v)));
        let (u, v) = near
            .filter(|(u, v)| m * v - n * u == 1)
            .min_by_key(|(u, v)| u * u + v * v)
            .unwrap_or((0, 1));
        let along = Vec2::new(f64::from(m), f64::from(n));
        let length = f64::from(g) / STONE_GRID * along.len();
        HatchLine {
            angle: along.angle(),
            base: Point2::new(f64::from(x0) / STONE_GRID, f64::from(y0) / STONE_GRID),
            offset: Vec2::new(f64::from(u), f64::from(v)),
            dashes: vec![length, length - along.len()],
        }
    });
    edges.collect()
}

fn greatest_divisor(a: i32, b: i32) -> i32 {
    let (mut a, mut b) = (a.abs(), b.abs());
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a.max(1)
}

/// 次に塗るときの模様。同じ起動の間、コマンドをまたいで覚える。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HatchSettings {
    pub pattern: HatchPattern,
    /// 利用者が決めた角度 [rad]。`None` なら絵のとおり。
    pub angle: Option<f64>,
    /// 前に塗ったか、欄で決めた間隔。
    pub spacing: Option<f64>,
    /// 間隔を、欄で決めたか。
    pub is_spacing_typed: bool,
}

/// 前に塗った間隔を、いまの表示でも使う範囲 [px]。外れたら、いまの表示に合わせて選び直す。
///
/// 同じ図の中では間隔をそろえたい。大きさの違う図では、前の間隔だと塗りつぶしに見えたり、1 本も入らなかったりする。
const KEEPS_SPACING_PX: std::ops::RangeInclusive<f64> = 4.0..=80.0;

impl HatchSettings {
    /// いま塗る角度 [rad]。
    #[must_use]
    pub fn angle_now(&self) -> f64 {
        self.angle.unwrap_or_else(|| self.pattern.first_angle())
    }

    /// いま塗る間隔。`px_len` … 画面の 1px に当たる図面の長さ。
    #[must_use]
    pub fn spacing_now(&self, px_len: f64) -> f64 {
        let is_readable = |s: &f64| KEEPS_SPACING_PX.contains(&(s / px_len));
        self.spacing
            .filter(|s| self.is_spacing_typed || is_readable(s))
            .unwrap_or_else(|| first_spacing(self.pattern, px_len))
    }

    /// いま塗る模様。
    #[must_use]
    pub fn fill_now(&self, px_len: f64) -> HatchFill {
        self.pattern
            .fill(self.angle_now(), self.spacing_now(px_len))
    }

    /// 模様を選んだ。角度は絵のとおりに戻し、間隔は細かさが同じくらいになる値にする。
    pub fn pick(&mut self, pattern: HatchPattern) {
        if pattern == self.pattern {
            return;
        }
        let before = std::mem::replace(&mut self.pattern, pattern);
        self.angle = None;
        self.spacing = self.spacing.map(|s| pattern.spacing_after(before, s));
    }

    /// 間隔を欄で決めた。
    pub fn set_spacing(&mut self, spacing: f64) {
        self.spacing = Some(spacing);
        self.is_spacing_typed = true;
    }

    /// 塗った。次も同じ間隔にする。
    pub fn keep_spacing(&mut self, px_len: f64) {
        if self.pattern != HatchPattern::Solid {
            self.spacing = Some(self.spacing_now(px_len));
        }
    }
}

#[cfg(test)]
mod tests;
