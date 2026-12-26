//! 紙の大きさ・尺度・置く場所。

use std::fmt;

use crate::geom::tolerance::{gt_len, is_zero_len};
use crate::geom::{Aabb, Point2, Vec2};

/// 用紙。大きさは mm。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Paper {
    /// 横。
    pub width: f64,
    /// 縦。
    pub height: f64,
}

/// 名前のある用紙。名前と、縦長に置いたときの大きさ。B は JIS。
pub const PAPERS: [(&str, Paper); 8] = [
    ("A4", Paper::new(210.0, 297.0)),
    ("A3", Paper::new(297.0, 420.0)),
    ("A2", Paper::new(420.0, 594.0)),
    ("A1", Paper::new(594.0, 841.0)),
    ("A0", Paper::new(841.0, 1189.0)),
    ("B5", Paper::new(182.0, 257.0)),
    ("B4", Paper::new(257.0, 364.0)),
    ("はがき", Paper::new(100.0, 148.0)),
];

impl Paper {
    /// 使える辺の長さ \[mm\]。上は PDF の決まり（200 インチ）。
    pub const SIDE: std::ops::RangeInclusive<f64> = 10.0..=5080.0;

    /// 横 `width`、縦 `height`。
    #[must_use]
    pub const fn new(width: f64, height: f64) -> Self {
        Self { width, height }
    }

    /// 横長に置いたもの。
    #[must_use]
    pub fn landscape(self) -> Self {
        let (short, long) = (self.width.min(self.height), self.width.max(self.height));
        Self::new(long, short)
    }

    /// 縦長に置いたもの。
    #[must_use]
    pub fn portrait(self) -> Self {
        let turned = self.landscape();
        Self::new(turned.height, turned.width)
    }

    /// `area` が大きく入る向きに置いたもの。どちらでも同じなら横長。
    #[must_use]
    pub fn turned_for(self, area: Aabb) -> Self {
        if area.height() > area.width() {
            self.portrait()
        } else {
            self.landscape()
        }
    }

    /// 紙の範囲。
    #[must_use]
    pub fn rect(self) -> Aabb {
        Aabb::new(Point2::ORIGIN, Point2::new(self.width, self.height))
    }
}

/// 尺度。紙の上の長さ : 図面の長さ。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ratio {
    /// 紙の上の長さ。
    pub paper: f64,
    /// 図面の長さ。
    pub drawing: f64,
}

impl Ratio {
    /// `paper` : `drawing`。
    #[must_use]
    pub const fn new(paper: f64, drawing: f64) -> Self {
        Self { paper, drawing }
    }

    /// 図面の 1 単位が、紙の上で何 mm か。
    #[must_use]
    pub fn factor(self) -> f64 {
        self.paper / self.drawing
    }
}

impl fmt::Display for Ratio {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.paper, self.drawing)
    }
}

/// 図面でよく使う、切りのよい尺度。大きく出る順。
pub const RATIOS: [Ratio; 16] = [
    Ratio::new(10.0, 1.0),
    Ratio::new(5.0, 1.0),
    Ratio::new(2.0, 1.0),
    Ratio::new(1.0, 1.0),
    Ratio::new(1.0, 2.0),
    Ratio::new(1.0, 3.0),
    Ratio::new(1.0, 5.0),
    Ratio::new(1.0, 10.0),
    Ratio::new(1.0, 20.0),
    Ratio::new(1.0, 30.0),
    Ratio::new(1.0, 50.0),
    Ratio::new(1.0, 100.0),
    Ratio::new(1.0, 200.0),
    Ratio::new(1.0, 300.0),
    Ratio::new(1.0, 500.0),
    Ratio::new(1.0, 1000.0),
];

/// `factor`（紙の mm / 図面の単位）を超えない、いちばん大きい切りのよい尺度。
///
/// [`RATIOS`] の外では 1・2・5 の並びを続ける。続けても見つからない大きさなら `None`。
#[must_use]
pub fn suggest(factor: f64) -> Option<Ratio> {
    /// 並びを続ける桁数。
    const DECADES: i32 = 12;
    let fits = |r: &Ratio| {
        let over = r.factor() / factor;
        over.is_finite() && !gt_len(over, 1.0)
    };
    if !factor.is_finite() || factor <= 0.0 {
        return None;
    }
    let steps = |decade: i32| [5.0, 2.0, 1.0].map(|n| n * 10_f64.powi(decade));
    let larger = (1..DECADES).rev().flat_map(steps);
    let larger = larger.map(|n| Ratio::new(n, 1.0));
    let smaller = (3..DECADES).flat_map(|decade| {
        let mut steps = steps(decade);
        steps.reverse();
        steps
    });
    let smaller = smaller.map(|n| Ratio::new(1.0, n));
    larger.chain(RATIOS).chain(smaller).find(fits)
}

/// 大きさの決め方。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Zoom {
    /// 余白の内側いっぱいに入れる。
    Fit,
    /// 決めた尺度で置く。
    Fixed(Ratio),
}

/// 紙に入っているか。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fitting {
    /// 余白の内側に収まる。
    Inside,
    /// 紙には収まるが、余白にかかる。
    OverMargin,
    /// 紙より大きい。はみ出した所は出ない。
    OverPaper,
}

/// 紙に置けない理由。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaceError {
    /// 範囲に何も無い。
    Empty,
    /// 範囲の大きさが 0 で、紙に合わせられない。
    NoSize,
    /// 座標が大きすぎて計算できない。
    TooLarge,
    /// 余白が紙の半分以上ある。
    Margin,
    /// 用紙の大きさが使えない。
    Paper,
    /// 尺度が正の数でない。
    Ratio,
}

impl fmt::Display for PlaceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Empty => "印刷する図形がありません",
            Self::NoSize => "範囲の大きさが 0 なので、紙に合わせられません。尺度を選んでください",
            Self::TooLarge => "図面の座標が大きすぎて、紙に置けません",
            Self::Margin => "余白が大きすぎて、図面を置く場所がありません",
            Self::Paper => "用紙の大きさは 10〜5080mm にしてください",
            Self::Ratio => "尺度は 0 より大きい数にしてください",
        })
    }
}

impl std::error::Error for PlaceError {}

/// 紙への置き方。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    /// 用紙（向きを決めたあと）。
    pub paper: Paper,
    /// 図面の範囲。
    pub area: Aabb,
    /// 図面の 1 単位が紙の上で何 mm か。
    pub factor: f64,
    /// 図面の範囲の左下の、紙の上の場所。
    pub origin: Point2,
    /// 紙に入っているか。
    pub fitting: Fitting,
}

impl Placed {
    /// 図面の範囲 `area` を `paper` に置く。`margin` は紙の縁からの余白 \[mm\]。
    ///
    /// `centered` なら紙の真ん中、そうでなければ余白の内側の左下。余白の内側に収まらなくても
    /// 紙には収まるときは、左下から紙に収まる所まで寄せる。
    ///
    /// # Errors
    ///
    /// 置けないとき（[`PlaceError`]）。はみ出すのは失敗ではない（[`Self::fitting`]）。
    pub fn new(
        area: Aabb,
        paper: Paper,
        margin: f64,
        zoom: Zoom,
        centered: bool,
    ) -> Result<Self, PlaceError> {
        if ![paper.width, paper.height]
            .iter()
            .all(|side| Paper::SIDE.contains(side))
        {
            return Err(PlaceError::Paper);
        }
        if area.is_empty() {
            return Err(PlaceError::Empty);
        }
        let size = area.size();
        if ![
            area.min.x, area.min.y, area.max.x, area.max.y, size.x, size.y,
        ]
        .iter()
        .all(|v| v.is_finite())
        {
            return Err(PlaceError::TooLarge);
        }
        let room = Vec2::new(paper.width - 2.0 * margin, paper.height - 2.0 * margin);
        // 余白が数でない（NaN）ときも、ここで断る。
        if !(margin >= 0.0 && room.x > 0.0 && room.y > 0.0) {
            return Err(PlaceError::Margin);
        }
        let factor = match zoom {
            Zoom::Fit if is_zero_len(size.x) && is_zero_len(size.y) => {
                return Err(PlaceError::NoSize)
            }
            // 片方が 0（水平な線 1 本など）なら無限大になり、もう片方が選ばれる。
            Zoom::Fit => (room.x / size.x).min(room.y / size.y),
            Zoom::Fixed(ratio) => ratio.factor(),
        };
        if !(factor.is_finite() && factor > 0.0) {
            return Err(PlaceError::Ratio);
        }
        let on_paper = size * factor;
        let over =
            |room_x: f64, room_y: f64| gt_len(on_paper.x, room_x) || gt_len(on_paper.y, room_y);
        let fitting = if over(paper.width, paper.height) {
            Fitting::OverPaper
        } else if over(room.x, room.y) {
            Fitting::OverMargin
        } else {
            Fitting::Inside
        };
        let start = |side: f64, length: f64| {
            if centered {
                (side - length) / 2.0
            } else {
                margin.min((side - length).max(0.0))
            }
        };
        let origin = Point2::new(
            start(paper.width, on_paper.x),
            start(paper.height, on_paper.y),
        );
        if !(origin.x.is_finite() && origin.y.is_finite()) {
            return Err(PlaceError::TooLarge);
        }
        Ok(Self {
            paper,
            area,
            factor,
            origin,
            fitting,
        })
    }

    /// 図面の範囲 `area` と余白だけの大きさの紙を作って置く。`margin` は紙の縁からの余白、`line_width` は線の
    /// 太さ \[mm\]（範囲の縁に乗った線が、紙の縁で半分に切れないように、その分も足す）。
    ///
    /// 大きさを決めるのは、`zoom` が [`Zoom::Fit`] なら紙の長いほうの辺 `long_side` \[mm\]、そうでなければ尺度。
    ///
    /// # Errors
    ///
    /// 置けないとき。尺度のせいで紙が大きくなりすぎるときは [`PlaceError::Paper`]。
    pub fn around(
        area: Aabb,
        zoom: Zoom,
        long_side: f64,
        margin: f64,
        line_width: f64,
    ) -> Result<Self, PlaceError> {
        if area.is_empty() {
            return Err(PlaceError::Empty);
        }
        let size = area.size();
        let drawing = size.x.max(size.y);
        if !drawing.is_finite() {
            return Err(PlaceError::TooLarge);
        }
        let border = 2.0 * margin + line_width;
        let (ratio, longest) = match zoom {
            Zoom::Fixed(ratio) => (ratio, f64::INFINITY),
            Zoom::Fit => {
                if is_zero_len(drawing) {
                    return Err(PlaceError::NoSize);
                }
                if long_side <= border {
                    return Err(PlaceError::Margin);
                }
                (Ratio::new(long_side - border, drawing), long_side)
            }
        };
        // 横か縦の 1 本線でも、紙に使える大きさを残す。
        let shortest = *Paper::SIDE.start();
        let side = |length: f64| {
            (length * ratio.factor() + border)
                .max(shortest)
                .min(longest)
        };
        let paper = Paper::new(side(size.x), side(size.y));
        Self::new(area, paper, margin, Zoom::Fixed(ratio), true)
    }

    /// 図面の点の、紙の上の場所。
    #[must_use]
    pub fn to_paper(&self, p: Point2) -> Point2 {
        self.origin + (p - self.area.min) * self.factor
    }

    /// 紙の上の点の、図面の場所。
    #[must_use]
    pub fn to_model(&self, p: Point2) -> Point2 {
        self.area.min + (p - self.origin) * (1.0 / self.factor)
    }

    /// 紙の上の矩形にあたる、図面の範囲。
    #[must_use]
    pub fn rect_to_model(&self, rect: Aabb) -> Aabb {
        Aabb::new(self.to_model(rect.min), self.to_model(rect.max))
    }

    /// 図面の範囲が、紙の上で占める所。
    #[must_use]
    pub fn area_on_paper(&self) -> Aabb {
        Aabb::new(self.to_paper(self.area.min), self.to_paper(self.area.max))
    }
}
