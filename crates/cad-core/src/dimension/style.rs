//! 寸法の見た目と、測った値の書き方。

use crate::error::{CadError, Result};
use crate::geom::tolerance::len_tolerance;

/// 寸法の見た目。長さは**紙の上の mm** で、図面の上の大きさは [`Self::scale`] を掛けたもの。
///
/// 名前つきの表ではなく寸法ごとに持つ。別の図面へ貼っても見た目が変わらない。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DimStyle {
    /// 文字（大文字）の高さ。正。
    pub text_height: f64,
    /// 矢印の長さ。正。
    pub arrow_size: f64,
    /// 矢印の形。
    pub arrow: ArrowShape,
    /// 測る点と補助線の間の離れ。0 以上。
    pub ext_offset: f64,
    /// 補助線が寸法線を越える長さ。0 以上。
    pub ext_overrun: f64,
    /// 文字と寸法線の離れ。0 以上。
    pub text_gap: f64,
    /// 文字の位置。
    pub text_place: TextPlace,
    /// 尺度。紙の 1mm が図面でいくつか（1:100 なら 100）。正。
    pub scale: f64,
    /// 長さの小数の桁。[`Self::MAX_DECIMALS`] まで。
    pub decimals: u8,
    /// 角度の小数の桁。[`Self::MAX_DECIMALS`] まで。
    pub angle_decimals: u8,
    /// 小数の末尾の 0 を消すか（100.00 → 100）。
    pub trim_zeros: bool,
    /// 3 桁ごとに「,」で区切るか。
    pub thousands: bool,
    /// 測った長さに掛けて出す数。角度には掛けない。正。
    pub measure_factor: f64,
}

/// 寸法線の端の形。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ArrowShape {
    /// 塗りつぶした矢印。
    #[default]
    Filled,
    /// 線 2 本の矢印。
    Open,
    /// 黒丸。
    Dot,
    /// 斜線。
    Oblique,
    /// 何も付けない。
    None,
}

impl ArrowShape {
    /// 全部の形。
    pub const ALL: [Self; 5] = [
        Self::Filled,
        Self::Open,
        Self::Dot,
        Self::Oblique,
        Self::None,
    ];

    /// 画面に出す名前。
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Filled => "塗りつぶし",
            Self::Open => "開き",
            Self::Dot => "黒丸",
            Self::Oblique => "斜線",
            Self::None => "なし",
        }
    }

    /// 向きのある形か。狭い寸法で外側に回すのは、これだけ。
    pub(super) fn is_pointed(self) -> bool {
        matches!(self, Self::Filled | Self::Open)
    }
}

/// 寸法線に対する、文字の位置（ADR-0090）。
///
/// 半径・直径を円の外から指すときの文字は、どれでも水平にする。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextPlace {
    /// 線の上に、線に沿わせて置く。
    #[default]
    Above,
    /// 線の間に、線に沿わせて置く。線は、文字の所で切る。
    Between,
    /// 線の間に、いつも水平に置く。線は、文字の所で切る。
    Level,
}

impl TextPlace {
    /// 全部の位置。
    pub const ALL: [Self; 3] = [Self::Above, Self::Between, Self::Level];

    /// 画面に出す名前。
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Above => "線の上",
            Self::Between => "線の間",
            Self::Level => "線の間（水平）",
        }
    }
}

impl Default for DimStyle {
    fn default() -> Self {
        Self {
            text_height: 2.5,
            arrow_size: 2.5,
            arrow: ArrowShape::Filled,
            ext_offset: 1.0,
            ext_overrun: 1.5,
            text_gap: 0.6,
            text_place: TextPlace::Above,
            scale: 1.0,
            decimals: 2,
            angle_decimals: 1,
            trim_zeros: true,
            thousands: false,
            measure_factor: 1.0,
        }
    }
}

impl DimStyle {
    /// 小数の桁の上限。
    pub const MAX_DECIMALS: u8 = 8;

    /// 値が使えるものか。
    ///
    /// # Errors
    ///
    /// 大きさ・尺度・倍率が正の有限の値でない、離れが負か有限でない、桁が多すぎる場合。
    pub fn validate(&self) -> Result<()> {
        use CadError::DegenerateGeometry;
        let positive = [
            self.text_height,
            self.arrow_size,
            self.scale,
            self.measure_factor,
        ];
        if !positive.iter().all(|v| v.is_finite() && *v > 0.0) {
            return Err(DegenerateGeometry(
                "寸法の文字・矢印の大きさと、尺度・倍率は、0 より大きい有限の値でなければなりません",
            ));
        }
        let gaps = [self.ext_offset, self.ext_overrun, self.text_gap];
        if !gaps.iter().all(|v| v.is_finite() && *v >= 0.0) {
            return Err(DegenerateGeometry(
                "寸法の離れと補助線の出は、0 以上の有限の値でなければなりません",
            ));
        }
        if self.decimals.max(self.angle_decimals) > Self::MAX_DECIMALS {
            return Err(DegenerateGeometry("寸法の小数の桁は 8 桁までです"));
        }
        Ok(())
    }

    /// 測った長さ（倍率を掛ける前）を、寸法に出す字にする。
    #[must_use]
    pub fn format_length(&self, length: f64) -> String {
        self.format(length * self.measure_factor, self.decimals)
    }

    /// 測った角度 \[rad\] を、寸法に出す字（度。記号は付けない）にする。
    #[must_use]
    pub fn format_angle(&self, radians: f64) -> String {
        self.format(radians.to_degrees(), self.angle_decimals)
    }

    /// 四捨五入・末尾の 0・桁区切り。**見せる字だけの丸め**で、測った値は変えない。
    fn format(&self, value: f64, decimals: u8) -> String {
        /// これより大きい数は、整数の桁も正確に持てないので、指数で書く。
        const TOO_LARGE: f64 = 1e15;
        let magnitude = value.abs();
        if !magnitude.is_finite() || magnitude >= TOO_LARGE {
            return format!("{value:e}");
        }
        // 計算の誤差で 12.345 が 12.344999… になっていても、また、ちょうど真ん中の 0.25 でも切り上げる。
        let unit = 10f64.powi(-i32::from(decimals));
        let nudge = len_tolerance(magnitude, 0.0).min(0.01 * unit);
        let digits = format!("{:.*}", usize::from(decimals), magnitude + nudge);
        let (whole, fraction) = digits.split_once('.').unwrap_or((&digits, ""));
        let fraction = if self.trim_zeros {
            fraction.trim_end_matches('0')
        } else {
            fraction
        };

        let mut out = String::new();
        if value < 0.0 && digits.bytes().any(|b| (b'1'..=b'9').contains(&b)) {
            out.push('-');
        }
        for (i, c) in whole.chars().enumerate() {
            if self.thousands && i > 0 && (whole.len() - i) % 3 == 0 {
                out.push(',');
            }
            out.push(c);
        }
        if !fraction.is_empty() {
            out.push('.');
            out.push_str(fraction);
        }
        out
    }
}
