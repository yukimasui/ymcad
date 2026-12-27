//! 寸法入力（Issue #20 段階 B）の計算。egui に依存しない純粋関数だけを置く。
//!
//! 点の指定待ちで基準点（`base`）があるとき、次の点を「base からの長さと角度」で
//! 指定できるようにする。どのツールが参加するかは `Tool::dimension_base` で
//! ツール自身が宣言する（ROTATE の数値は角度、SCALE の数値は倍率なので、
//! 一律には効かせられない。ADR-0036）。
//!
//! - **角度は度**、+X 方向から**反時計回り**、**絶対角**（直前の線分からの相対角ではない）
//! - 長さは 0 より大きい有限の数だけ受け付ける。`NaN` や無限大は座標へ流さず
//!   [`DimError`] で止める（座標に入ると図形が消えて原因が追えない）
//!
//! ここにある関数は、ラバーバンド・クリック・`Enter` の 3 経路から同じように使う。
//! 経路ごとに計算を書くと、見えている線と実際に入る点がずれる。

use cad_core::geom::tolerance::is_zero_len;
use cad_core::geom::{Point2, Vec2};

use super::calc::{self, Typed};
use super::coord;
use crate::properties::{fmt_fixed, fmt_num};

/// 寸法入力の欄。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Field {
    /// 長さ。数字を打ち始めるとまずここに入る。
    #[default]
    Length,
    /// 角度 [度]。
    Angle,
    /// 矩形の幅。
    Width,
    /// 矩形の高さ。
    Height,
}

impl Field {
    /// Tab で移る先。2 欄を巡回する。
    #[must_use]
    pub fn next(self) -> Self {
        match self {
            Self::Length => Self::Angle,
            Self::Angle => Self::Length,
            Self::Width => Self::Height,
            Self::Height => Self::Width,
        }
    }

    /// 同じ 2 欄のうち、はじめに打つほう。
    fn first(self) -> Self {
        match self {
            Self::Length | Self::Angle => Self::Length,
            Self::Width | Self::Height => Self::Width,
        }
    }
}

/// 寸法入力の欄の見せ方。どの欄を出し、何と呼ぶか（ツールが決める）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DimKind {
    /// 「長さ」「角度」の 2 欄（ふつう）。
    #[default]
    LengthAngle,
    /// 「弦の長さ」「角度」の 2 欄（POLYLINE の円弧）。弧に沿った長さと取り違えないように。
    ChordAngle,
    /// 「半径」の 1 欄だけ（円の四分点のグリップ。Issue #30 段階 2）。角度は半径に意味が無いので
    /// 出さず、`Tab` でも移らない（`Tab` は半径を固定するだけ）。
    Radius,
    /// 「距離」の 1 欄だけ。OFFSET など、点ではなく値だけを決める段階（`Tool::takes_distance`）と、決まった向きに
    /// だけ動く点（`Tool::moves_along`）。
    Distance,
    /// 「高さ」の 1 欄だけ（傾いた矩形）。[`Self::Distance`] と同じく、値だけを決める。
    Rise,
    /// 「幅」「高さ」の 2 欄（RECTANGLE の対角）。値は大きさで、伸びる側はカーソルで決まる。
    WidthHeight,
    /// 中心からの「幅」「高さ」の 2 欄。値は矩形全体の大きさなので、角までは半分ずつ。
    CenteredWidthHeight,
}

impl DimKind {
    /// 出す欄（並び順）。
    #[must_use]
    pub fn fields(self) -> &'static [Field] {
        match self {
            Self::LengthAngle | Self::ChordAngle => &[Field::Length, Field::Angle],
            Self::Radius | Self::Distance | Self::Rise => &[Field::Length],
            Self::WidthHeight | Self::CenteredWidthHeight => &[Field::Width, Field::Height],
        }
    }

    /// 欄の名前。
    #[must_use]
    pub fn name(self, field: Field) -> &'static str {
        match (self, field) {
            (Self::Radius, Field::Length) => "半径",
            (Self::Distance, Field::Length) => "距離",
            (Self::Rise, Field::Length) | (_, Field::Height) => "高さ",
            (Self::ChordAngle, Field::Length) => "弦の長さ",
            (_, Field::Width) => "幅",
            (_, Field::Length) => "長さ",
            (_, Field::Angle) => "角度",
        }
    }

    /// 履歴に残す寸法入力の表示（`長さ 100.0000 角度 90.00°` / `半径 7.0000`）。
    /// カーソルから決めた欄は書かない。
    #[must_use]
    pub fn describe(self, v: DimValues) -> String {
        let fields = [Field::Length, Field::Angle, Field::Width, Field::Height].into_iter();
        let described = fields.filter_map(|f| {
            let value = v.get(f)?;
            Some(format!("{} {}", self.name(f), f.format(value)))
        });
        described.collect::<Vec<_>>().join(" ")
    }

    /// 基点から矩形の角までが、幅・高さの何倍か。幅・高さの欄でなければ `None`。
    fn box_share(self) -> Option<f64> {
        match self {
            Self::WidthHeight => Some(1.0),
            Self::CenteredWidthHeight => Some(0.5),
            _ => None,
        }
    }

    /// 欄の値（欠けている欄はカーソルから決める）から点を作る。長さ・角度なら [`resolve`]。
    ///
    /// 幅・高さは、カーソルのある側へ伸ばす。カーソルが真上・真横（か、無い）なら右・上。
    ///
    /// # Errors
    ///
    /// [`DimError`] の各場合。
    pub fn resolve(
        self,
        base: Point2,
        cursor: Option<Point2>,
        v: DimValues,
    ) -> Result<Point2, DimError> {
        let Some(share) = self.box_share() else {
            return resolve(base, cursor, v);
        };
        let along = |size: Option<f64>, from: f64, at: Option<f64>| match (size, at) {
            (Some(size), at) => {
                let size = check_size(size)? * share;
                Ok(if at.is_some_and(|at| at < from) {
                    from - size
                } else {
                    from + size
                })
            }
            (None, Some(at)) => Ok(at),
            (None, None) => Err(DimError::NoCorner),
        };
        let x = along(v.width, base.x, cursor.map(|c| c.x))?;
        let y = along(v.height, base.y, cursor.map(|c| c.y))?;
        if x.is_finite() && y.is_finite() {
            Ok(Point2::new(x, y))
        } else {
            Err(DimError::BadSize)
        }
    }

    /// 固定した値でカーソルを拘束する。クリックで入る点。
    ///
    /// # Errors
    ///
    /// 決まらないとき（カーソルが基点と同じで向きが無い、角度だけ固定していて
    /// カーソルがその反対側か真横にある）。**クリックでも点を入れない**
    /// （`Enter` と同じ扱い）。カーソルの位置をそのまま入れると、固定を無視した点が入る。
    pub fn constrain(
        self,
        base: Point2,
        cursor: Point2,
        locks: DimValues,
    ) -> Result<Point2, DimError> {
        self.resolve(base, Some(cursor), locks)
    }

    /// 点を決められなかった理由の文。辺から測る「距離」では、辺に沿って動かしても向きは決まらない。
    #[must_use]
    pub fn explain(self, why: DimError) -> &'static str {
        match (self, why) {
            (Self::Distance, DimError::NoDirection) => {
                "向きが決まりません。カーソルを作図領域の上で辺から離してください"
            }
            _ => why.message(),
        }
    }

    /// ラバーバンドの先。[`Self::constrain`] と同じ点で、決まらないときは基点に縮める。
    ///
    /// カーソルの位置のまま描くと「クリックすればそこに入る」と見えるが、実際には
    /// クリックは断られる。基点に縮めて線を消し、欄の長さも 0 にして「ここでは決まらない」と見せる。
    #[must_use]
    pub fn rubber_band(self, base: Point2, cursor: Point2, locks: DimValues) -> Point2 {
        self.constrain(base, cursor, locks).unwrap_or(base)
    }

    /// 欄に出す、いまの値（基点 → カーソル）。
    #[must_use]
    pub fn live(self, base: Point2, cursor: Point2) -> DimValues {
        if let Some(share) = self.box_share() {
            let size = (cursor - base) / share;
            return DimValues {
                width: Some(size.x.abs()),
                height: Some(size.y.abs()),
                ..DimValues::default()
            };
        }
        let live = live(base, cursor);
        DimValues {
            length: Some(live.length),
            angle_deg: live.angle_deg,
            ..DimValues::default()
        }
    }
}

/// 入力欄のバッファの分類。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BufferKind {
    /// 空（空白だけを含む）。
    Empty,
    /// 数値 1 つとして読める（計算した値も。`1200-45*2`）。
    Number(f64),
    /// 数値を打っている途中（`-` や `.` だけ・`1200-`）か、計算できない式（`1/0`）。欄の表示は続けるが、値としては使わない。
    ///
    /// これを「それ以外」に入れると、`-45` や `.5` を打ち始めた瞬間に欄が消えて
    /// 通常の入力欄に戻り、次の 1 文字でまた欄が出る。入力欄がそのたびに跳ねる。
    Incomplete,
    /// 座標（`,` `@` `<`）やオプション（英字）など、数値以外。
    /// 欄の表示をやめ、従来どおり座標・オプションとして解釈する。
    Other,
}

impl BufferKind {
    /// 寸法入力の欄を出し続けてよい中身か。
    #[must_use]
    pub fn keeps_fields(self) -> bool {
        !matches!(self, Self::Other)
    }
}

/// 寸法入力の欄（長さ・角度）を出すか。
///
/// - `participating` … 実行中のツールが寸法入力に参加していて基点がある
/// - `dynamic` … 動的入力がオン（欄はカーソル横にだけ出す）
/// - `buffer` … 数値以外を打っていたら出さない（座標・オプションとして従来どおり扱う）
///
/// 欄を出している間だけ、固定値をラバーバンドとクリックに効かせる。
/// 欄が見えないのに拘束が効くと、カーソルと違う点が入る理由が分からない。
#[must_use]
pub fn shows_fields(participating: bool, dynamic: bool, buffer: BufferKind) -> bool {
    participating && dynamic && buffer.keeps_fields()
}

/// バッファを分類する。全角の数字・記号は半角として扱う（ADR-0002）。
///
/// **変換中のバッファに対して呼ばないこと。** 未確定文字列が入っている（ADR-0002）。
#[must_use]
pub fn classify(buffer: &str) -> BufferKind {
    let normalized = coord::normalize_ascii(buffer);
    let t = normalized.trim();
    if t.is_empty() {
        return BufferKind::Empty;
    }
    let is_plain = |c: char| c.is_ascii_digit() || matches!(c, '.' | '+' | '-');
    match calc::read(t) {
        Typed::Calculated(n) => BufferKind::Number(n),
        // 直せば通るので、欄は出したままにする。理由は確定したときに出す。
        Typed::Unfinished(_) | Typed::Broken(_) => BufferKind::Incomplete,
        // `1e3` のような指数表記は英字を含むので「それ以外」に回す（オプションの英字と
        // 見分けられないため）。
        Typed::Number(_) | Typed::Other if !t.chars().all(is_plain) => BufferKind::Other,
        Typed::Number(n) => BufferKind::Number(n),
        Typed::Other => BufferKind::Incomplete,
    }
}

/// 長さと角度の値。固定した値（錠前）にも、`Enter` で確定する値にも使う。
///
/// `None` の欄は「カーソルから決める」を意味する。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DimValues {
    /// 長さ。
    pub length: Option<f64>,
    /// 角度 [度]。
    pub angle_deg: Option<f64>,
    /// 矩形の幅。
    pub width: Option<f64>,
    /// 矩形の高さ。
    pub height: Option<f64>,
}

impl DimValues {
    /// 大きさ（長さか、幅と高さの両方）が決まっていて、カーソルは向きか側だけを決めるか。
    #[must_use]
    pub fn has_size(self) -> bool {
        self.length.or(self.width.and(self.height)).is_some()
    }

    /// どの欄にも値が無いか。
    #[must_use]
    pub fn is_empty(self) -> bool {
        self == Self::default()
    }

    /// 指定の欄の値。
    #[must_use]
    pub fn get(self, field: Field) -> Option<f64> {
        match field {
            Field::Length => self.length,
            Field::Angle => self.angle_deg,
            Field::Width => self.width,
            Field::Height => self.height,
        }
    }

    /// 指定の欄に値を入れたもの。
    #[must_use]
    pub fn with(mut self, field: Field, value: f64) -> Self {
        match field {
            Field::Length => self.length = Some(value),
            Field::Angle => self.angle_deg = Some(value),
            Field::Width => self.width = Some(value),
            Field::Height => self.height = Some(value),
        }
        self
    }
}

/// 寸法入力で点を決められなかった理由。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DimError {
    /// カーソルの位置が無いか基点と同じで、向きが決まらない。
    NoDirection,
    /// 長さが 0 以下、または有限でない。
    BadLength,
    /// 角度が有限でない。
    BadAngle,
    /// 角度だけが決まっていて、カーソルがその向きの反対側（または真横）にある。
    BehindAngle,
    /// 幅か高さが 0 以下、または有限でない。
    BadSize,
    /// 幅か高さの片方が無く、カーソルの位置も無い。
    NoCorner,
}

/// カーソルが作図領域の上に無くて断るときの文に、必ず入れる言葉。断った数字を欄に残すかを、これで見分ける
/// （[`CommandLine::lacks_cursor`](super::CommandLine::lacks_cursor)）。
pub const NEEDS_CURSOR: &str = "カーソルを作図領域の上";

impl DimError {
    /// コマンドラインに出す文。
    #[must_use]
    pub fn message(self) -> &'static str {
        match self {
            Self::NoDirection => {
                "向きが決まりません。カーソルを作図領域の上で基点から離してください"
            }
            Self::BadLength => "長さは 0 より大きい有限の数で指定してください",
            Self::BadSize => {
                "幅と高さは 0 より大きい有限の数で指定してください（伸びる側はカーソルで決まります）"
            },
            Self::NoCorner => {
                "角が決まりません。幅と高さを両方打つか、カーソルを作図領域の上に置いてください"
            }
            Self::BadAngle => "角度は有限の数（度）で指定してください",
            Self::BehindAngle => {
                "カーソルが指定の角度の反対側にあるため長さが決まりません。長さも指定してください"
            }
        }
    }
}

/// 長さとして使える値か。
fn check_length(length: f64) -> Result<f64, DimError> {
    if length.is_finite() && length > 0.0 && !is_zero_len(length) {
        Ok(length)
    } else {
        Err(DimError::BadLength)
    }
}

/// 幅・高さとして使える値か。
fn check_size(size: f64) -> Result<f64, DimError> {
    check_length(size).map_err(|_| DimError::BadSize)
}

/// 角度として使える値か。
fn check_angle(angle_deg: f64) -> Result<f64, DimError> {
    if angle_deg.is_finite() {
        Ok(angle_deg)
    } else {
        Err(DimError::BadAngle)
    }
}

/// 欄を固定（錠前）してよい値か。長さは正、角度は有限であること。
///
/// # Errors
///
/// 長さが 0 以下・有限でない、角度が有限でないとき。
pub fn check_lock(field: Field, value: f64) -> Result<f64, DimError> {
    match field {
        Field::Length => check_length(value),
        Field::Angle => check_angle(value),
        Field::Width | Field::Height => check_size(value),
    }
}

/// 角度 [度] の向きの単位ベクトル。
///
/// 90° の倍数はちょうどの値にする。`cos(90°)` は浮動小数点では 0 にならず
/// （約 6×10⁻¹⁷）、真上に 100 引いたつもりの線の終点 X が基点からわずかにずれる。
fn unit(angle_deg: f64) -> Vec2 {
    let quarter = angle_deg / 90.0;
    if quarter.fract() == 0.0 {
        // ちょうど 0, 1, 2, 3 のどれかになる。
        let q = quarter.rem_euclid(4.0);
        if q < 0.5 {
            Vec2::X
        } else if q < 1.5 {
            Vec2::Y
        } else if q < 2.5 {
            -Vec2::X
        } else {
            -Vec2::Y
        }
    } else {
        Vec2::from_angle(angle_deg.to_radians())
    }
}

/// 長さと角度から点を作る。
///
/// # Errors
///
/// 長さが 0 以下・有限でない、角度が有限でない、結果が有限でないとき。
pub fn point_at(base: Point2, length: f64, angle_deg: f64) -> Result<Point2, DimError> {
    let length = check_length(length)?;
    let angle_deg = check_angle(angle_deg)?;
    finite(base + unit(angle_deg) * length)
}

/// 座標が有限か。巨大な長さで桁あふれすると無限大になる。座標へ流さない。
fn finite(p: Point2) -> Result<Point2, DimError> {
    if p.x.is_finite() && p.y.is_finite() {
        Ok(p)
    } else {
        Err(DimError::BadLength)
    }
}

/// 基点からカーソルへ向かう単位ベクトル。カーソルが無いか基点と同じなら `None`。
fn direction(base: Point2, cursor: Option<Point2>) -> Option<Vec2> {
    (cursor? - base).normalized()
}

/// 寸法の値（欠けている欄はカーソルから決める）から点を作る。
///
/// - 長さ・角度とも有り … その点
/// - 長さだけ … カーソルの向きにその長さ（直接距離入力と同じ）
/// - 角度だけ … カーソルをその角度の半直線へ正射影した点
/// - どちらも無し … カーソルの位置
///
/// # Errors
///
/// [`DimError`] の各場合。向きや長さが決まらないときに勝手な点を作らない。
pub fn resolve(base: Point2, cursor: Option<Point2>, v: DimValues) -> Result<Point2, DimError> {
    match (v.length, v.angle_deg) {
        (Some(length), Some(angle)) => point_at(base, length, angle),
        (Some(length), None) => {
            let length = check_length(length)?;
            let dir = direction(base, cursor).ok_or(DimError::NoDirection)?;
            // 単位方向をそのまま伸ばす。角度（度）へ直して戻すと、atan2 → 度 → cos/sin の
            // 往復で誤差が乗り、`1` と打った線の長さが 1.0000000000000047 になっていた。
            finite(base + dir * length)
        }
        (None, Some(angle)) => {
            let angle = check_angle(angle)?;
            let c = cursor.ok_or(DimError::NoDirection)?;
            let along = (c - base).dot(unit(angle));
            if along > 0.0 && !is_zero_len(along) {
                point_at(base, along, angle)
            } else {
                Err(DimError::BehindAngle)
            }
        }
        (None, None) => cursor.ok_or(DimError::NoDirection),
    }
}

/// 直接距離入力。カーソルの向きに `length` だけ進んだ点。
///
/// # Errors
///
/// 長さが 0 以下・有限でない、カーソルが無いか基点と同じとき。
pub fn direct_distance(
    base: Point2,
    cursor: Option<Point2>,
    length: f64,
) -> Result<Point2, DimError> {
    resolve(
        base,
        cursor,
        DimValues {
            length: Some(length),
            ..DimValues::default()
        },
    )
}

/// 欄にライブ表示する値（基点 → カーソル）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Live {
    /// 長さ。
    pub length: f64,
    /// 角度 [度]（0 以上 360 未満）。長さが 0 のときは向きが無いので `None`。
    pub angle_deg: Option<f64>,
}

/// 基点からカーソルまでの長さと角度。
#[must_use]
pub fn live(base: Point2, cursor: Point2) -> Live {
    let d = cursor - base;
    Live {
        length: d.len(),
        angle_deg: d.normalized().map(|u| {
            let deg = u.angle().to_degrees().rem_euclid(360.0);
            // rem_euclid は -0.0 付近で 360.0 を返しうる。表示が 360.00 にならないように。
            if deg >= 360.0 {
                0.0
            } else {
                deg
            }
        }),
    }
}

/// 長さの表示（小数 4 桁。ステータスバーの座標と揃える）。
#[must_use]
pub fn format_length(length: f64) -> String {
    fmt_num(length)
}

/// 角度の表示（小数 2 桁）。ごくわずかに下がる右向きの線は、丸めると 360 になる。それは 0 と書く。
#[must_use]
pub fn format_angle(angle_deg: f64) -> String {
    let text = fmt_fixed(angle_deg, 2);
    let text = if text == "360.00" { "0.00" } else { &text };
    format!("{text}°")
}

impl Field {
    /// この欄の値の表示。
    #[must_use]
    pub fn format(self, value: f64) -> String {
        match self {
            Self::Angle => format_angle(value),
            Self::Length | Self::Width | Self::Height => format_length(value),
        }
    }
}

/// 寸法入力の欄の状態（入力中の欄と固定した値）。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DimState {
    /// いま入力中の欄。
    pub field: Field,
    /// 固定した値（錠前）。
    pub locks: DimValues,
}

/// `Tab` を押したときの結果。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TabOutcome {
    /// 欄を移った。`consumed` が真ならバッファの値で固定したので、バッファを空にする。
    Moved { consumed: bool },
    /// 欄を出していない（数値以外を打っている）。`Tab` は何もしない。
    Ignored,
    /// 打っている値では固定できない（長さが 0 以下など）。欄もバッファもそのまま。
    Rejected(DimError),
}

impl DimState {
    /// すべての固定を外し、はじめの欄へ戻る。
    pub fn reset(&mut self) {
        *self = Self {
            field: self.field.first(),
            locks: DimValues::default(),
        };
    }

    /// 欄の見せ方が変わった。固定を外し、`kind` のはじめの欄にする。
    pub fn start(&mut self, kind: DimKind) {
        *self = Self {
            field: kind.fields()[0],
            locks: DimValues::default(),
        };
    }

    /// `Tab`。バッファが数値なら今の欄をその値で固定し、次の欄へ移る。
    ///
    /// 空なら固定せずに移るだけ（既に固定してある値はそのまま）。
    /// 打ちかけ（`-` だけなど）は値にならないので何もしない。
    pub fn tab(&mut self, buffer: BufferKind) -> TabOutcome {
        let consumed = match buffer {
            BufferKind::Other => return TabOutcome::Ignored,
            BufferKind::Incomplete => return TabOutcome::Rejected(self.incomplete_error()),
            BufferKind::Empty => false,
            BufferKind::Number(v) => match check_lock(self.field, v) {
                Ok(v) => {
                    self.locks = self.locks.with(self.field, v);
                    true
                }
                Err(e) => return TabOutcome::Rejected(e),
            },
        };
        self.field = self.field.next();
        TabOutcome::Moved { consumed }
    }

    /// 欄の見せ方 `kind` での `Tab`。出していない欄へは移らない（[`DimKind::Radius`] では
    /// 半径を固定するだけで、欄は半径のまま）。
    pub fn tab_in(&mut self, kind: DimKind, buffer: BufferKind) -> TabOutcome {
        let outcome = self.tab(buffer);
        if !kind.fields().contains(&self.field) {
            self.field = kind.fields()[0];
        }
        outcome
    }

    fn incomplete_error(self) -> DimError {
        match self.field {
            Field::Length => DimError::BadLength,
            Field::Angle => DimError::BadAngle,
            Field::Width | Field::Height => DimError::BadSize,
        }
    }

    /// `Esc`。固定か入力があれば全部解除して `true`（中断はしない）。
    /// 何も無ければ `false`（呼び出し側が従来どおり中断する）。
    pub fn escape(&mut self, buffer: BufferKind) -> bool {
        let has_input = !matches!(buffer, BufferKind::Empty);
        if self.locks.is_empty() && !has_input {
            return false;
        }
        self.reset();
        true
    }

    /// `Enter` で確定する値。固定値に、入力中の欄の値を重ねる。
    ///
    /// 固定も入力も無ければ `None`（呼び出し側は従来どおり空 Enter として扱う）。
    /// 数値以外を打っているときも `None`（座標・オプションとして扱う）。
    #[must_use]
    pub fn enter_values(self, buffer: BufferKind) -> Option<DimValues> {
        match buffer {
            // 打ちかけ（`-` だけなど）は値にならない。固定値だけで確定すると打った文字を
            // 黙って捨てることになるので、従来の経路に任せてエラーを出させる。
            BufferKind::Other | BufferKind::Incomplete => None,
            BufferKind::Number(v) => Some(self.locks.with(self.field, v)),
            BufferKind::Empty => (!self.locks.is_empty()).then_some(self.locks),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_core::geom::tolerance::eq_len;

    fn p(x: f64, y: f64) -> Point2 {
        Point2::new(x, y)
    }

    fn assert_point(actual: Point2, expected: Point2) {
        assert!(
            eq_len(actual.x, expected.x) && eq_len(actual.y, expected.y),
            "{actual:?} != {expected:?}"
        );
    }

    const BASE: Point2 = Point2 { x: 10.0, y: 20.0 };

    // ---- 長さ・角度から点 ----------------------------------------------------

    #[test]
    fn axis_angles_are_exact() {
        // 90° の倍数はちょうどの値になる（cos(90°) の誤差を持ち込まない）。
        assert_eq!(point_at(BASE, 100.0, 0.0), Ok(p(110.0, 20.0)));
        assert_eq!(point_at(BASE, 100.0, 90.0), Ok(p(10.0, 120.0)));
        assert_eq!(point_at(BASE, 100.0, 180.0), Ok(p(-90.0, 20.0)));
        assert_eq!(point_at(BASE, 100.0, 270.0), Ok(p(10.0, -80.0)));
    }

    #[test]
    fn every_quadrant_is_counter_clockwise_from_plus_x() {
        let r = 2.0_f64.sqrt();
        let cases = [
            (45.0, p(1.0, 1.0)),
            (135.0, p(-1.0, 1.0)),
            (225.0, p(-1.0, -1.0)),
            (315.0, p(1.0, -1.0)),
        ];
        for (deg, dir) in cases {
            let got = point_at(BASE, r, deg).unwrap();
            assert_point(got, p(BASE.x + dir.x, BASE.y + dir.y));
        }
    }

    #[test]
    fn negative_and_over_360_angles_wrap() {
        assert_eq!(point_at(BASE, 100.0, -90.0), Ok(p(10.0, -80.0)));
        assert_eq!(point_at(BASE, 100.0, 450.0), Ok(p(10.0, 120.0)));
        assert_eq!(point_at(BASE, 100.0, -360.0), Ok(p(110.0, 20.0)));
        assert_point(
            point_at(BASE, 100.0, 405.0).unwrap(),
            point_at(BASE, 100.0, 45.0).unwrap(),
        );
        assert_point(
            point_at(BASE, 100.0, -45.0).unwrap(),
            point_at(BASE, 100.0, 315.0).unwrap(),
        );
    }

    #[test]
    fn bad_lengths_and_angles_are_rejected() {
        for len in [0.0, -1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(point_at(BASE, len, 0.0), Err(DimError::BadLength), "{len}");
            assert_eq!(
                direct_distance(BASE, Some(p(50.0, 20.0)), len),
                Err(DimError::BadLength),
                "{len}"
            );
        }
        for ang in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(point_at(BASE, 1.0, ang), Err(DimError::BadAngle), "{ang}");
        }
        // 桁あふれで無限大になる長さも座標へ流さない。
        assert_eq!(
            point_at(p(f64::MAX, 0.0), f64::MAX, 0.0),
            Err(DimError::BadLength)
        );
    }

    // ---- 直接距離入力 --------------------------------------------------------

    #[test]
    fn direct_distance_follows_the_cursor_direction() {
        // カーソルの距離は関係なく、向きだけを使う。
        let got = direct_distance(BASE, Some(p(13.0, 24.0)), 50.0).unwrap();
        assert_point(got, p(40.0, 60.0));
        let got = direct_distance(BASE, Some(p(-1000.0, 20.0)), 5.0).unwrap();
        assert_point(got, p(5.0, 20.0));
    }

    /// 直接距離入力は単位方向をそのまま伸ばした点になる（角度へ直して戻さない）。
    /// 往復させると、`1` と打った線の長さが 1.0000000000000047 になっていた。
    #[test]
    fn direct_distance_does_not_round_trip_through_degrees() {
        for cursor in [p(13.0, 24.0), p(11.0, 27.0), p(-3.0, 9.0), p(10.7, 19.2)] {
            let dir = (cursor - BASE)
                .normalized()
                .expect("前提: 基点から離れている");
            for length in [1.0, 7.0, 1000.0, 0.25] {
                let got = direct_distance(BASE, Some(cursor), length).unwrap();
                assert_eq!(got, BASE + dir * length, "{cursor:?} {length}");
                assert!(eq_len(got.dist(BASE), length), "{cursor:?} {length}");
            }
        }
    }

    #[test]
    fn direct_distance_needs_a_direction() {
        assert_eq!(
            direct_distance(BASE, Some(BASE), 50.0),
            Err(DimError::NoDirection),
            "カーソルが基点と同じ"
        );
        assert_eq!(
            direct_distance(BASE, None, 50.0),
            Err(DimError::NoDirection),
            "カーソルが無い"
        );
    }

    // ---- 固定による拘束 -------------------------------------------------------

    fn locks(length: Option<f64>, angle_deg: Option<f64>) -> DimValues {
        DimValues {
            length,
            angle_deg,
            ..DimValues::default()
        }
    }

    fn constrain(base: Point2, cursor: Point2, locks: DimValues) -> Result<Point2, DimError> {
        DimKind::LengthAngle.constrain(base, cursor, locks)
    }

    fn rubber_band(base: Point2, cursor: Point2, locks: DimValues) -> Point2 {
        DimKind::LengthAngle.rubber_band(base, cursor, locks)
    }

    #[test]
    fn length_lock_keeps_the_direction_free() {
        let got = constrain(BASE, p(10.0, 25.0), locks(Some(100.0), None)).unwrap();
        assert_point(got, p(10.0, 120.0));
        let got = constrain(BASE, p(13.0, 24.0), locks(Some(10.0), None)).unwrap();
        assert_point(got, p(16.0, 28.0));
    }

    #[test]
    fn angle_lock_projects_onto_the_ray() {
        // 0° に固定 → Y を捨てて X だけが効く。
        let got = constrain(BASE, p(60.0, 70.0), locks(None, Some(0.0))).unwrap();
        assert_point(got, p(60.0, 20.0));
        // 45° に固定 → (10,0) 方向の成分のうち 45° 方向の分。
        let got = constrain(BASE, p(20.0, 20.0), locks(None, Some(45.0))).unwrap();
        assert_point(got, p(15.0, 25.0));
        assert_eq!(
            rubber_band(BASE, p(60.0, 70.0), locks(None, Some(0.0))),
            p(60.0, 20.0),
            "ラバーバンドもクリックと同じ点"
        );
    }

    #[test]
    fn angle_lock_behind_the_ray_does_not_invent_a_point() {
        // 半直線の反対側。Enter でもクリックでも止め、ラバーバンドは基点に縮める。
        let c = p(0.0, 20.0);
        assert_eq!(
            resolve(BASE, Some(c), locks(None, Some(0.0))),
            Err(DimError::BehindAngle)
        );
        assert_eq!(
            constrain(BASE, c, locks(None, Some(0.0))),
            Err(DimError::BehindAngle),
            "クリックでも点を作らない"
        );
        assert_eq!(rubber_band(BASE, c, locks(None, Some(0.0))), BASE);
        // 真横（射影の長さ 0）も同じ。
        assert_eq!(
            constrain(BASE, p(10.0, 50.0), locks(None, Some(0.0))),
            Err(DimError::BehindAngle)
        );
    }

    #[test]
    fn both_locks_fix_the_point_regardless_of_the_cursor() {
        for c in [p(-500.0, 3.0), BASE, p(1.0, 1.0)] {
            assert_eq!(
                constrain(BASE, c, locks(Some(100.0), Some(90.0))),
                Ok(p(10.0, 120.0))
            );
        }
        assert_eq!(
            resolve(BASE, None, locks(Some(100.0), Some(90.0))),
            Ok(p(10.0, 120.0)),
            "両方決まっていればカーソルが無くてもよい"
        );
    }

    #[test]
    fn cursor_on_the_base_does_not_make_a_point() {
        assert_eq!(
            constrain(BASE, BASE, locks(Some(100.0), None)),
            Err(DimError::NoDirection),
            "長さだけ固定では向きが無い"
        );
        assert_eq!(
            constrain(BASE, BASE, locks(None, Some(30.0))),
            Err(DimError::BehindAngle),
            "角度だけ固定では長さが 0"
        );
        assert_eq!(rubber_band(BASE, BASE, locks(Some(100.0), None)), BASE);
    }

    #[test]
    fn no_locks_leave_the_cursor_alone() {
        let c = p(33.0, 44.0);
        assert_eq!(constrain(BASE, c, DimValues::default()), Ok(c));
        assert_eq!(rubber_band(BASE, c, DimValues::default()), c);
    }

    /// 拘束した点にもう一度拘束をかけても動かない（ラバーバンドの点と
    /// その点でクリックした結果が一致する前提）。
    #[test]
    fn constrain_is_idempotent() {
        for l in [
            locks(Some(40.0), None),
            locks(None, Some(30.0)),
            locks(Some(40.0), Some(30.0)),
        ] {
            let once = constrain(BASE, p(70.0, 90.0), l).unwrap();
            let twice = constrain(BASE, once, l).unwrap();
            assert_point(twice, once);
        }
    }

    // ---- ライブ表示 -----------------------------------------------------------

    #[test]
    fn live_values_are_absolute_ccw_degrees() {
        let v = live(BASE, p(10.0, 120.0));
        assert!(eq_len(v.length, 100.0));
        assert!(eq_len(v.angle_deg.unwrap(), 90.0));
        let v = live(BASE, p(10.0, -80.0));
        assert!(eq_len(v.angle_deg.unwrap(), 270.0), "負ではなく 0〜360");
        let v = live(BASE, p(110.0, 20.0));
        assert!(eq_len(v.angle_deg.unwrap(), 0.0));
        assert_eq!(live(BASE, BASE).angle_deg, None, "長さ 0 では向きが無い");
    }

    /// カーソルが無くて断る文は、どれも [`NEEDS_CURSOR`] を含む。含まないと、断った数字が欄に残らない。
    #[test]
    fn refusals_for_want_of_a_cursor_say_so() {
        for (kind, why) in [
            (DimKind::LengthAngle, DimError::NoDirection),
            (DimKind::Distance, DimError::NoDirection),
            (DimKind::WidthHeight, DimError::NoCorner),
        ] {
            let text = kind.explain(why);
            assert!(text.contains(NEEDS_CURSOR), "{kind:?}: {text}");
        }
        for why in [
            DimError::BadLength,
            DimError::BadAngle,
            DimError::BadSize,
            DimError::BehindAngle,
        ] {
            assert!(!why.message().contains(NEEDS_CURSOR), "{why:?}");
        }
    }

    #[test]
    fn formats_follow_the_status_bar() {
        assert_eq!(format_length(100.0), "100.0000");
        assert_eq!(format_angle(90.0), "90.00°");
        assert_eq!(format_angle(359.999), "0.00°");
        assert_eq!(format_angle(359.99), "359.99°");
        assert_eq!(format_angle(-0.001), "0.00°");
        assert_eq!(format_length(-0.0), "0.0000");
        assert_eq!(
            DimKind::LengthAngle.describe(locks(Some(100.0), Some(90.0))),
            "長さ 100.0000 角度 90.00°"
        );
        assert_eq!(
            DimKind::LengthAngle.describe(locks(Some(5.0), None)),
            "長さ 5.0000"
        );
        assert_eq!(
            DimKind::Radius.describe(locks(Some(7.0), None)),
            "半径 7.0000",
            "円の四分点のグリップでは「半径」"
        );
    }

    // ---- バッファの分類 ---------------------------------------------------------

    #[test]
    fn buffer_classification() {
        assert_eq!(classify(""), BufferKind::Empty);
        assert_eq!(classify("  "), BufferKind::Empty);
        assert_eq!(classify("100"), BufferKind::Number(100.0));
        assert_eq!(classify(" 12.5 "), BufferKind::Number(12.5));
        assert_eq!(classify("-45"), BufferKind::Number(-45.0));
        assert_eq!(classify("１００"), BufferKind::Number(100.0), "全角");
        assert_eq!(classify("-"), BufferKind::Incomplete);
        assert_eq!(classify("."), BufferKind::Incomplete);
        assert_eq!(classify("100,50"), BufferKind::Other);
        assert_eq!(classify("@10<45"), BufferKind::Other);
        assert_eq!(classify("@"), BufferKind::Other);
        assert_eq!(classify("C"), BufferKind::Other);
        assert_eq!(classify("1e3"), BufferKind::Other, "指数表記は英字扱い");
        assert_eq!(classify("nan"), BufferKind::Other);
        assert_eq!(classify("inf"), BufferKind::Other);
        assert_eq!(classify("1200-45*2"), BufferKind::Number(1110.0), "計算");
        for text in ["1200-", "100/", "(1+2", "1/0", "50*sq"] {
            assert_eq!(classify(text), BufferKind::Incomplete, "{text}");
        }
        for text in ["2P", "sqrt", "100/3,5", "@50<360/7"] {
            assert_eq!(classify(text), BufferKind::Other, "{text}");
        }
    }

    // ---- 欄の巡回・固定・解除 -----------------------------------------------------

    #[test]
    fn tab_cycles_between_the_two_fields() {
        assert_eq!(Field::Length.next(), Field::Angle);
        assert_eq!(Field::Angle.next(), Field::Length);

        let mut s = DimState::default();
        assert_eq!(s.field, Field::Length, "最初は長さ");
        assert_eq!(
            s.tab(BufferKind::Empty),
            TabOutcome::Moved { consumed: false }
        );
        assert_eq!(s.field, Field::Angle);
        assert!(s.locks.is_empty(), "空の Tab は固定しない");
        s.tab(BufferKind::Empty);
        assert_eq!(s.field, Field::Length, "巡回する");
    }

    #[test]
    fn tab_locks_the_current_field_with_the_typed_number() {
        let mut s = DimState::default();
        assert_eq!(
            s.tab(BufferKind::Number(100.0)),
            TabOutcome::Moved { consumed: true }
        );
        assert_eq!(s.locks, locks(Some(100.0), None));
        assert_eq!(s.field, Field::Angle);
        s.tab(BufferKind::Number(-30.0));
        assert_eq!(s.locks, locks(Some(100.0), Some(-30.0)), "負の角度は可");
        // 固定済みの欄へ戻って打ち直すと上書き。
        s.tab(BufferKind::Number(5.0));
        assert_eq!(s.locks, locks(Some(5.0), Some(-30.0)));
        // 空の Tab では固定は残る。
        s.tab(BufferKind::Empty);
        s.tab(BufferKind::Empty);
        assert_eq!(s.locks, locks(Some(5.0), Some(-30.0)));
    }

    /// 「半径」だけの欄（円の四分点のグリップ）では、Tab は半径を固定するだけで角度の欄へ移らない。
    #[test]
    fn radius_only_tab_locks_the_radius_and_stays() {
        assert_eq!(DimKind::Radius.fields(), &[Field::Length]);
        assert_eq!(DimKind::Radius.name(Field::Length), "半径");
        assert_eq!(DimKind::LengthAngle.name(Field::Length), "長さ");
        let mut s = DimState::default();
        assert_eq!(
            s.tab_in(DimKind::Radius, BufferKind::Number(7.0)),
            TabOutcome::Moved { consumed: true }
        );
        assert_eq!(s.locks, locks(Some(7.0), None));
        assert_eq!(s.field, Field::Length, "角度の欄へは移らない");
        s.tab_in(DimKind::Radius, BufferKind::Empty);
        assert_eq!(s.field, Field::Length);
        // ふつうの欄では移る（`tab` と同じ）。
        let mut s = DimState::default();
        s.tab_in(DimKind::LengthAngle, BufferKind::Empty);
        assert_eq!(s.field, Field::Angle);
    }

    #[test]
    fn tab_rejects_bad_lengths_and_ignores_non_numbers() {
        let mut s = DimState::default();
        for bad in [0.0, -5.0] {
            assert_eq!(
                s.tab(BufferKind::Number(bad)),
                TabOutcome::Rejected(DimError::BadLength)
            );
            assert_eq!(s, DimState::default(), "欄も固定も変わらない");
        }
        assert_eq!(
            s.tab(BufferKind::Incomplete),
            TabOutcome::Rejected(DimError::BadLength)
        );
        assert_eq!(s.tab(BufferKind::Other), TabOutcome::Ignored);
        assert_eq!(s, DimState::default());
    }

    #[test]
    fn escape_clears_locks_and_input_before_cancelling() {
        let mut s = DimState::default();
        assert!(!s.escape(BufferKind::Empty), "何も無ければ中断に回す");

        s.tab(BufferKind::Number(100.0));
        assert!(s.escape(BufferKind::Empty), "固定があれば解除");
        assert_eq!(s, DimState::default());
        assert!(!s.escape(BufferKind::Empty), "2 回目で中断");

        assert!(s.escape(BufferKind::Number(3.0)), "入力だけでも解除");
        assert!(s.escape(BufferKind::Other), "数値以外の入力でも解除");
    }

    #[test]
    fn enter_combines_locks_with_the_typed_value() {
        let mut s = DimState::default();
        assert_eq!(
            s.enter_values(BufferKind::Empty),
            None,
            "空 Enter は従来どおり"
        );
        assert_eq!(
            s.enter_values(BufferKind::Number(100.0)),
            Some(locks(Some(100.0), None)),
            "長さだけ = 直接距離入力"
        );
        assert_eq!(s.enter_values(BufferKind::Other), None);

        s.tab(BufferKind::Number(100.0));
        assert_eq!(
            s.enter_values(BufferKind::Number(90.0)),
            Some(locks(Some(100.0), Some(90.0)))
        );
        assert_eq!(
            s.enter_values(BufferKind::Empty),
            Some(locks(Some(100.0), None)),
            "入力が無ければ固定値だけ（角度はカーソルから）"
        );
        assert_eq!(s.enter_values(BufferKind::Other), None, "座標を打てば座標");
        assert_eq!(
            s.enter_values(BufferKind::Incomplete),
            None,
            "打ちかけを黙って捨てない"
        );
    }

    #[test]
    fn fields_are_shown_only_for_numbers_in_participating_tools_with_dynamic_input() {
        for kind in [
            BufferKind::Empty,
            BufferKind::Number(1.0),
            BufferKind::Incomplete,
        ] {
            assert!(shows_fields(true, true, kind), "{kind:?}");
            assert!(!shows_fields(false, true, kind), "参加していない {kind:?}");
            assert!(!shows_fields(true, false, kind), "動的入力オフ {kind:?}");
        }
        assert!(!shows_fields(true, true, BufferKind::Other), "座標・英字");
    }

    /// 幅と高さは大きさで、伸びる側はカーソルのある側。中心からなら、半分ずつ。
    #[test]
    fn width_and_height_grow_toward_the_cursor() {
        let size = |width, height| DimValues {
            width,
            height,
            ..DimValues::default()
        };
        let (base, both) = (Point2::new(1.0, 2.0), size(Some(8.0), Some(6.0)));
        for (sx, sy) in [(1.0, 1.0), (-1.0, 1.0), (-1.0, -1.0), (1.0, -1.0)] {
            let cursor = Point2::new(1.0 + sx * 40.0, 2.0 + sy * 30.0);
            for (kind, share) in [
                (DimKind::WidthHeight, 1.0),
                (DimKind::CenteredWidthHeight, 0.5),
            ] {
                let at = |v| kind.resolve(base, Some(cursor), v).expect("決まる");
                let far = Point2::new(1.0 + sx * 8.0 * share, 2.0 + sy * 6.0 * share);
                assert!(at(both).eq_tol(far), "{kind:?} {cursor:?}");
                let only_width = at(size(Some(8.0), None));
                assert!(only_width.eq_tol(Point2::new(far.x, cursor.y)), "{kind:?}");
                assert!(at(DimValues::default()).eq_tol(cursor), "{kind:?}");
                // 欄に見えている値を打つと、カーソルの所に戻る。
                assert!(at(kind.live(base, cursor)).eq_tol(cursor), "{kind:?}");
            }
        }
        let kind = DimKind::WidthHeight;
        assert!(kind.resolve(base, None, both).is_ok(), "両方あれば決まる");
        let one = kind.resolve(base, None, size(Some(8.0), None));
        assert_eq!(one, Err(DimError::NoCorner));
        for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert!(kind
                .resolve(base, None, size(Some(bad), Some(1.0)))
                .is_err());
        }
    }
}
