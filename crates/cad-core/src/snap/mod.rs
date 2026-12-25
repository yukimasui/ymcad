//! オブジェクトスナップ（OSNAP）。
//!
//! カーソル近傍の図形から、吸い付ける点（[`SnapKind`]）の候補を検出する。空間インデックス（[`index`]）で候補エンティティを絞り込み、
//! 候補生成（[`detect`]）で実際の点を計算する。

pub mod detect;
pub mod index;

pub use detect::{detect, detect_best, detect_on_shapes, SnapQuery};
pub use index::SpatialIndex;

use crate::entity::EntityId;
use crate::geom::Point2;

/// スナップの種類。優先順位の高い順に並べる。
///
/// 優先順位が効くのは、カーソルからの距離がほぼ同じときだけ（[`detect`]）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SnapKind {
    /// 端点。
    Endpoint,
    /// 中点。
    Midpoint,
    /// 円・円弧の中心。
    Center,
    /// 図心。閉じたポリラインの面積の重心。
    Centroid,
    /// 四半円点。円・円弧の、図面の軸に対して 0・90・180・270 度の点。
    Quadrant,
    /// 交点。
    Intersection,
    /// 挿入点。インスタンスの基点と、文字の揃えの基準点。
    Insertion,
    /// 垂線の足。
    Perpendicular,
    /// 接点。直前の点から円・円弧へ引いた接線が触れる点。
    Tangent,
    /// 最近点。
    Nearest,
}

impl SnapKind {
    /// 優先順位。小さいほど優先。
    ///
    /// 列挙子の宣言順がそのまま優先順位になっているため、`Ord` の導出結果と一致する。
    #[must_use]
    pub fn priority(self) -> u8 {
        self as u8
    }

    /// 図形だけで決まる点か。垂線・接点は直前の点で、最近点はカーソルの位置で変わるので違う。
    #[must_use]
    pub fn is_point(self) -> bool {
        !self.needs_base() && self != Self::Nearest
    }

    /// 直前に確定した点が無いと決まらない種類か。
    #[must_use]
    pub fn needs_base(self) -> bool {
        matches!(self, Self::Perpendicular | Self::Tangent)
    }

    /// 表示名。
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Endpoint => "端点",
            Self::Midpoint => "中点",
            Self::Center => "中心",
            Self::Centroid => "図心",
            Self::Quadrant => "四半円点",
            Self::Intersection => "交点",
            Self::Insertion => "挿入点",
            Self::Perpendicular => "垂線",
            Self::Tangent => "接点",
            Self::Nearest => "最近点",
        }
    }

    /// 全種類を優先順位順に。
    #[must_use]
    pub fn all() -> [SnapKind; 10] {
        [
            Self::Endpoint,
            Self::Midpoint,
            Self::Center,
            Self::Centroid,
            Self::Quadrant,
            Self::Intersection,
            Self::Insertion,
            Self::Perpendicular,
            Self::Tangent,
            Self::Nearest,
        ]
    }
}

/// 直前の点から引いているもの。接点の場所が変わる。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TangentBy {
    /// 線。直前の点から引いた接線が触れる点。
    Line,
    /// 直前の点を中心とする円か、直前の点を直径の端とする円。その円が触れる点。
    Circle,
}

/// 垂線と接点の元になる、直前の点。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SnapBase {
    /// 直前の点。
    pub point: Point2,
    /// 何の接点か。`None` なら、接点を出さない（指した点と、できる図形の通る所が違うとき）。
    pub tangent: Option<TangentBy>,
}

impl From<Point2> for SnapBase {
    /// 線を引いているとき。
    fn from(point: Point2) -> Self {
        Self {
            point,
            tangent: Some(TangentBy::Line),
        }
    }
}

/// 検出したスナップ候補。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SnapCandidate {
    /// スナップ先の点（モデル座標）。
    pub point: Point2,
    /// 種類。
    pub kind: SnapKind,
    /// 由来のエンティティ。交点は 2 つ絡むので代表 1 つでよい。
    pub entity: EntityId,
    /// カーソルからの距離。
    pub distance: f64,
}

/// どの種類を有効にするか。種類ごとに 1 ビットで持つ。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SnapModes(u16);

impl SnapModes {
    /// 全種類を有効にする。
    #[must_use]
    pub fn all() -> Self {
        SnapKind::all().into_iter().collect()
    }

    /// 全種類を無効にする。
    #[must_use]
    pub fn none() -> Self {
        Self(0)
    }

    /// `kind` だけを有効にする。
    #[must_use]
    pub fn only(kind: SnapKind) -> Self {
        Self(Self::bit(kind))
    }

    fn bit(kind: SnapKind) -> u16 {
        1 << kind.priority()
    }

    /// 指定した種類が有効か。
    #[must_use]
    pub fn is_enabled(&self, kind: SnapKind) -> bool {
        self.0 & Self::bit(kind) != 0
    }

    /// 指定した種類の有効/無効を切り替える。
    pub fn set(&mut self, kind: SnapKind, on: bool) {
        if on {
            self.0 |= Self::bit(kind);
        } else {
            self.0 &= !Self::bit(kind);
        }
    }

    /// 有効な種類を優先順位順に。
    pub fn enabled(self) -> impl Iterator<Item = SnapKind> {
        SnapKind::all()
            .into_iter()
            .filter(move |kind| self.is_enabled(*kind))
    }
}

impl FromIterator<SnapKind> for SnapModes {
    fn from_iter<I: IntoIterator<Item = SnapKind>>(kinds: I) -> Self {
        kinds.into_iter().fold(Self::none(), |mut modes, kind| {
            modes.set(kind, true);
            modes
        })
    }
}

impl Default for SnapModes {
    /// 最近点のほかは全部有効。最近点は図形の上ならどこでも吸い付くので、ふだん有効だと、何も無い
    /// 所を指したつもりでも線の上へ引き寄せられる。
    fn default() -> Self {
        let mut modes = Self::all();
        modes.set(SnapKind::Nearest, false);
        modes
    }
}

/// テスト専用の決定的な疑似乱数生成器。
///
/// `rand` クレートに依存できないため、`index.rs` / `detect.rs` のランダムテストで
/// 共有して使う 32bit LCG（Numerical Recipes の定数）。
#[cfg(test)]
pub(crate) mod test_util {
    /// 32bit の線形合同法による疑似乱数生成器。
    pub struct Lcg(u32);

    impl Lcg {
        /// シード値から作る。`0` だと停留するため奇数に補正する。
        pub fn new(seed: u32) -> Self {
            Self(seed | 1)
        }

        /// 次の疑似乱数値 `[0, 2^32)` を返す。
        pub fn next_u32(&mut self) -> u32 {
            self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            self.0
        }

        /// `[lo, hi)` の範囲の `f64` を返す。
        ///
        /// `u32 -> f64` は常に無損失なので `cast_precision_loss` に触れない。
        pub fn next_f64(&mut self, lo: f64, hi: f64) -> f64 {
            let unit = f64::from(self.next_u32()) / f64::from(u32::MAX);
            lo + unit * (hi - lo)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn priority_matches_declaration_order() {
        let kinds = SnapKind::all();
        for w in kinds.windows(2) {
            assert!(
                w[0].priority() < w[1].priority(),
                "{:?} は {:?} より優先されるべき",
                w[0],
                w[1]
            );
        }
    }

    #[test]
    fn priority_ordering_matches_spec() {
        assert!(SnapKind::Endpoint.priority() < SnapKind::Midpoint.priority());
        assert!(SnapKind::Midpoint.priority() < SnapKind::Center.priority());
        assert!(SnapKind::Center.priority() < SnapKind::Centroid.priority());
        assert!(SnapKind::Centroid.priority() < SnapKind::Quadrant.priority());
        assert!(SnapKind::Quadrant.priority() < SnapKind::Intersection.priority());
        assert!(SnapKind::Intersection.priority() < SnapKind::Insertion.priority());
        assert!(SnapKind::Insertion.priority() < SnapKind::Perpendicular.priority());
        assert!(SnapKind::Perpendicular.priority() < SnapKind::Tangent.priority());
        assert!(SnapKind::Tangent.priority() < SnapKind::Nearest.priority());
    }

    #[test]
    fn all_has_ten_kinds_in_priority_order() {
        let kinds = SnapKind::all();
        assert_eq!(kinds.len(), 10);
        let mut sorted = kinds;
        sorted.sort_by_key(|k| k.priority());
        assert_eq!(kinds, sorted);
    }

    /// `SnapKind::all()` に種別が入れ忘れられていないかを検査する（Issue #44）。
    ///
    /// ワイルドカード（`_`）を使わない match により、列挙子を足すとこのテストが
    /// コンパイルエラーになる。**そうなったら、この match と `all()`（と戻り値の型の
    /// 要素数）の両方に足すこと。** match だけ直して `all()` を忘れると、末尾に足した
    /// 種別は検出できない（Rust の安定版には列挙子を数える手段が無いため、
    /// コンパイルエラーを合図にしている）。途中に足した場合は priority がずれて落ちる。
    #[test]
    fn all_covers_all_kinds_via_exhaustive_match() {
        // ワイルドカードを使わない match で全列挙子を網羅する。
        // 列挙子が増えると、この match が非網羅になってコンパイルエラーになる。
        fn index_by_exhaustive_match(k: SnapKind) -> usize {
            match k {
                SnapKind::Endpoint => 0,
                SnapKind::Midpoint => 1,
                SnapKind::Center => 2,
                SnapKind::Centroid => 3,
                SnapKind::Quadrant => 4,
                SnapKind::Intersection => 5,
                SnapKind::Insertion => 6,
                SnapKind::Perpendicular => 7,
                SnapKind::Tangent => 8,
                SnapKind::Nearest => 9,
            }
        }

        let kinds = SnapKind::all();
        // 各要素が正しいインデックスと priority を持つことを確認。
        for (i, kind) in kinds.iter().enumerate() {
            assert_eq!(
                index_by_exhaustive_match(*kind),
                i,
                "{:?} はインデックス {} で all() に含まれるべき",
                kind,
                i
            );
            assert_eq!(
                kind.priority() as usize,
                i,
                "{:?} の priority は {} であるべき",
                kind,
                i
            );
        }
    }

    #[test]
    fn label_text_matches_spec() {
        assert_eq!(SnapKind::Endpoint.label(), "端点");
        assert_eq!(SnapKind::Midpoint.label(), "中点");
        assert_eq!(SnapKind::Center.label(), "中心");
        assert_eq!(SnapKind::Centroid.label(), "図心");
        assert_eq!(SnapKind::Quadrant.label(), "四半円点");
        assert_eq!(SnapKind::Intersection.label(), "交点");
        assert_eq!(SnapKind::Insertion.label(), "挿入点");
        assert_eq!(SnapKind::Perpendicular.label(), "垂線");
        assert_eq!(SnapKind::Tangent.label(), "接点");
        assert_eq!(SnapKind::Nearest.label(), "最近点");
    }

    #[test]
    fn modes_all_enables_everything() {
        let m = SnapModes::all();
        for k in SnapKind::all() {
            assert!(m.is_enabled(k), "{k:?} は all() で有効なはず");
        }
    }

    #[test]
    fn modes_none_disables_everything() {
        let m = SnapModes::none();
        for k in SnapKind::all() {
            assert!(!m.is_enabled(k), "{k:?} は none() で無効なはず");
        }
    }

    #[test]
    fn modes_default_is_all_but_nearest() {
        let off: Vec<_> = SnapKind::all()
            .into_iter()
            .filter(|k| !SnapModes::default().is_enabled(*k))
            .collect();
        assert_eq!(off, [SnapKind::Nearest]);
    }

    #[test]
    fn modes_can_be_listed_and_collected() {
        for kind in SnapKind::all() {
            assert_eq!(SnapModes::only(kind).enabled().collect::<Vec<_>>(), [kind]);
        }
        let default = SnapModes::default();
        assert_eq!(default.enabled().collect::<SnapModes>(), default);
        assert_eq!(SnapModes::none().enabled().count(), 0);
    }

    /// 図形だけで決まる点は、直前の点やカーソルで動く種類より必ず優先順位が高い。
    #[test]
    fn the_points_come_before_the_others() {
        let points = SnapKind::all().map(SnapKind::is_point);
        assert_eq!(points.iter().filter(|p| **p).count(), 7);
        assert!(points.is_sorted_by(|a, b| a >= b));
    }

    #[test]
    fn modes_set_toggles_individual_kind() {
        let mut m = SnapModes::all();
        m.set(SnapKind::Center, false);
        assert!(!m.is_enabled(SnapKind::Center));
        // 他は影響を受けない。
        assert!(m.is_enabled(SnapKind::Endpoint));
        assert!(m.is_enabled(SnapKind::Nearest));

        m.set(SnapKind::Center, true);
        assert!(m.is_enabled(SnapKind::Center));
    }
}
