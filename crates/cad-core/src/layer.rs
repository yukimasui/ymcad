//! レイヤ（画層）。
//!
//! Phase 1 では色・表示/非表示・ロックまで。線種は Phase 5 で追加した。

use std::collections::BTreeMap;
use std::sync::LazyLock;

use crate::entity::Entity;
use crate::error::{CadError, Result};

/// レイヤの識別子。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LayerId(u32);

impl LayerId {
    /// DXF で必ず存在する既定レイヤ `"0"`。削除できない。
    pub const ZERO: Self = Self(0);

    /// 内部表現。
    #[must_use]
    pub const fn index(self) -> u32 {
        self.0
    }
}

/// AutoCAD Color Index。DXF のグループコード 62 に対応する。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AciColor(pub u8);

impl AciColor {
    /// 既定色（白 / 黒 — 背景に応じて反転する慣習）。
    pub const WHITE: Self = Self(7);
    /// 赤。
    pub const RED: Self = Self(1);

    /// RGB 値。昔からの CAD（LibreCAD など）と同じ表。
    ///
    /// | 番号 | 色 |
    /// |---|---|
    /// | 1〜9 | 決まった 9 色 |
    /// | 10〜249 | 10 番ごとに色相が 15° ずつ回り、1 の位で明るさと彩度が変わる |
    /// | 250〜255 | 灰色の 6 段（255 は白） |
    ///
    /// 0（BYBLOCK）は色の番号ではないので、見える灰色を返しておく。
    ///
    /// `cad-core` は UI に依存できないので、色は素の `(u8, u8, u8)` で返す。
    #[must_use]
    pub fn rgb(self) -> (u8, u8, u8) {
        let gray = |v| (v, v, v);
        match self.0 {
            0 => gray(160),
            1 => (255, 0, 0),
            2 => (255, 255, 0),
            3 => (0, 255, 0),
            4 => (0, 255, 255),
            5 => (0, 0, 255),
            6 => (255, 0, 255),
            7 => gray(255),
            8 => gray(128),
            9 => gray(192),
            n @ 10..=249 => wheel(n),
            250 => gray(51),
            251 => gray(91),
            252 => gray(132),
            253 => gray(173),
            254 => gray(214),
            255 => gray(255),
        }
    }

    /// 背景 `background` の上に描くときの色。
    ///
    /// 番号の色のまま描くと背景に沈むものだけを、[`READABLE_CONTRAST`] の差がつくところまで寄せる
    /// （ADR-0077）。図面に残る番号は変わらない。
    ///
    /// - 暗い背景では明るくする。ただし 1〜9 番は、番号の色のまま出す
    /// - 明るい背景では黒へ寄せる。白（7 番・255 番）は、灰色で止めずに黒にする
    ///
    /// ほかの CAD の図面は、7 番より 10 番から先の暗い色を多く使う。暗い背景では線が見えなかった。
    #[must_use]
    pub fn rgb_on(self, background: (u8, u8, u8)) -> (u8, u8, u8) {
        let rgb = self.rgb();
        let color = to_linear(rgb);
        let (light, ground) = (luminance(color), luminance(to_linear(background)));
        if contrast(light, ground) >= READABLE_CONTRAST {
            return rgb;
        }
        let is_dark_ground = contrast(1.0, ground) > contrast(0.0, ground);
        if !is_dark_ground {
            if rgb == (255, 255, 255) {
                return (0, 0, 0);
            }
            let wanted = (ground + FLARE) / READABLE_CONTRAST - FLARE;
            return from_linear(color.map(|v| v * wanted / light));
        }
        if self.0 < 10 {
            return rgb;
        }
        let wanted = (ground + FLARE) * READABLE_CONTRAST - FLARE;
        // まず、色みを保ったまま明るくする。足りる倍率の半分で止めないと、暗い赤が赤（1 番）と
        // 同じ色になる。残りは白を混ぜる。
        let brightest = color.into_iter().fold(0.0, f64::max);
        let enough = (wanted / light).min(1.0 / brightest);
        let color = color.map(|v| v * (1.0 + enough) / 2.0);
        let light = luminance(color);
        let white = ((wanted - light) / (1.0 - light)).max(0.0);
        from_linear(color.map(|v| v + (1.0 - v) * white))
    }

    /// 見た目がいちばん近い色（1〜255 番）。同じだけ近ければ小さい番号。
    ///
    /// 近さは CIELAB の距離で測る。RGB のままの距離だと、黒が暗い赤（18 番）に、薄い桃色が灰色になる
    /// （ADR-0070 の決定 9）。
    #[must_use]
    pub fn nearest(r: u8, g: u8, b: u8) -> Self {
        /// 1〜255 番の [`lab`]。
        static PALETTE: LazyLock<Vec<(AciColor, [f64; 3])>> = LazyLock::new(|| {
            let aci = (1..=u8::MAX).map(AciColor);
            aci.map(|c| (c, lab(c.rgb()))).collect()
        });
        let wanted = lab((r, g, b));
        let distances = PALETTE
            .iter()
            .map(|(aci, of)| (squared_distance(wanted, *of), *aci));
        let nearest = distances.min_by(|(a, _), (b, _)| a.total_cmp(b));
        nearest.map_or(Self::WHITE, |(_, aci)| aci)
    }
}

/// 10〜249 番の色。
///
/// 色相は 10 番（赤）から 15° ずつ。1 の位は 2 番ごとに暗くなり、偶数は彩度 100%、奇数は 50%。
fn wheel(n: u8) -> (u8, u8, u8) {
    const VALUES: [u16; 5] = [255, 204, 153, 127, 76];
    let (hue, shade) = (u16::from(n / 10 - 1), n % 10);
    let value = VALUES[usize::from(shade / 2)];
    // 成分の強さを、明るさの 8 分の 1 で数える。いちばん暗い成分は、彩度 100% で 0、50% で半分。
    let low = u16::from(shade % 2) * 4;
    // 色相が 60° 回る間に、成分が 1 つだけ、暗いほうの端から明るいほうの端へ動く。
    let toward_full = |step: u16| low + (8 - low) * step / 4;
    let (up, down) = (toward_full(hue % 4), toward_full(4 - hue % 4));
    let (r, g, b) = match hue / 4 {
        0 => (8, up, low),
        1 => (down, 8, low),
        2 => (low, 8, up),
        3 => (low, down, 8),
        4 => (up, low, 8),
        _ => (8, low, down),
    };
    let channel = |strength: u16| u8::try_from(value * strength / 8).unwrap_or(u8::MAX);
    (channel(r), channel(g), channel(b))
}

/// 背景に沈まずに読める、明るさの比（[`contrast`]）。WCAG が、図の線に求めている値。
const READABLE_CONTRAST: f64 = 3.0;

/// 画面に映り込む光。黒でもこれだけは明るい（WCAG）。
const FLARE: f64 = 0.05;

/// 明るさの比（WCAG）。同じ明るさなら 1、白と黒で 21。
fn contrast(a: f64, b: f64) -> f64 {
    (a.max(b) + FLARE) / (a.min(b) + FLARE)
}

/// 目に感じる明るさ。黒が 0、白が 1。
fn luminance([r, g, b]: [f64; 3]) -> f64 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// 画面の色（sRGB）を、光の強さ（0〜1）にする。混ぜる・明るくする計算は、こちらで行う。
fn to_linear((r, g, b): (u8, u8, u8)) -> [f64; 3] {
    [r, g, b].map(|v| {
        let v = f64::from(v) / 255.0;
        if v <= 0.040_45 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    })
}

/// [`to_linear`] の逆。
#[allow(
    clippy::cast_possible_truncation,
    reason = "0〜255 の成分に丸めるだけ。範囲は clamp で保証している"
)]
fn from_linear(linear: [f64; 3]) -> (u8, u8, u8) {
    let [r, g, b] = linear.map(|v| {
        let v = if v <= 0.003_130_8 {
            v * 12.92
        } else {
            1.055 * v.powf(1.0 / 2.4) - 0.055
        };
        (v.clamp(0.0, 1.0) * 255.0).round() as u8
    });
    (r, g, b)
}

/// CIELAB（白は D65）。明るさ（0 が黒、100 が白）と、色味の 2 つ（灰色はどちらも 0）。
///
/// 距離が、人の目に見える色の違いにほぼ比例する。
pub(crate) fn lab(rgb: (u8, u8, u8)) -> [f64; 3] {
    let [r, g, b] = to_linear(rgb);
    let f = |t: f64| {
        if t > 216.0 / 24_389.0 {
            t.cbrt()
        } else {
            (24_389.0 / 27.0 * t + 16.0) / 116.0
        }
    };
    let x = f((0.412_456 * r + 0.357_576 * g + 0.180_438 * b) / 0.950_47);
    let y = f(0.212_673 * r + 0.715_152 * g + 0.072_175 * b);
    let z = f((0.019_334 * r + 0.119_192 * g + 0.950_304 * b) / 1.088_83);
    [116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z)]
}

/// 2 つの色（[`lab`]）の距離の 2 乗。
pub(crate) fn squared_distance(a: [f64; 3], b: [f64; 3]) -> f64 {
    let squares = a.iter().zip(b).map(|(a, b)| (a - b).powi(2));
    squares.sum()
}

/// エンティティの色指定。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ColorSpec {
    /// レイヤの色に従う。
    #[default]
    ByLayer,
    /// 個別指定。
    Aci(AciColor),
}

/// 線種。画面にはこの線種で描き、DXF には定義（`LTYPE`）も書く（ADR-0076）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, PartialOrd, Ord, Hash)]
pub enum LineType {
    /// 実線。
    #[default]
    Continuous,
    /// 破線。
    Dashed,
    /// 一点鎖線。
    Center,
    /// 隠線。
    Hidden,
}

impl LineType {
    /// DXF の線種名（`"CONTINUOUS"`, `"DASHED"`, `"CENTER"`, `"HIDDEN"`）。
    #[must_use]
    pub fn dxf_name(self) -> &'static str {
        match self {
            Self::Continuous => "CONTINUOUS",
            Self::Dashed => "DASHED",
            Self::Center => "CENTER",
            Self::Hidden => "HIDDEN",
        }
    }

    /// 表示名（`"実線"`, `"破線"`, `"一点鎖線"`, `"隠線"`）。
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Continuous => "実線",
            Self::Dashed => "破線",
            Self::Center => "一点鎖線",
            Self::Hidden => "隠線",
        }
    }

    /// 全種類。
    #[must_use]
    pub fn all() -> [LineType; 4] {
        [Self::Continuous, Self::Dashed, Self::Center, Self::Hidden]
    }

    /// 破線パターン。線分の「描く長さ, 空ける長さ, ...」の繰り返しを
    /// **図面単位ではなく画面 px** で返す。実線なら空スライス。
    #[must_use]
    pub fn dash_pattern_px(self) -> &'static [f64] {
        match self {
            Self::Continuous => &[],
            Self::Dashed => &[6.0, 4.0],
            Self::Center => &[12.0, 3.0, 3.0, 3.0],
            Self::Hidden => &[3.0, 3.0],
        }
    }

    /// 紙に出すときの破線パターン \[mm\]。並びは [`Self::dash_pattern_px`] と同じで、尺度では変わらない。
    #[must_use]
    pub fn dash_pattern_mm(self) -> &'static [f64] {
        match self {
            Self::Continuous => &[],
            Self::Dashed => &[3.0, 2.0],
            Self::Center => &[6.0, 1.5, 1.5, 1.5],
            Self::Hidden => &[1.5, 1.5],
        }
    }
}

/// レイヤ 1 つぶんの属性。
#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    /// レイヤ名。DXF R12 では大文字・空白なしが安全。
    pub name: String,
    /// レイヤの色。
    pub color: AciColor,
    /// 表示するか。非表示のレイヤは描画からも選択からも除外する。
    pub visible: bool,
    /// ロックされているか。ロック中は選択も編集もできない。
    pub locked: bool,
    /// 線種。
    pub linetype: LineType,
}

impl Layer {
    /// 既定の属性で作る。
    #[must_use]
    pub fn new(name: impl Into<String>, color: AciColor) -> Self {
        Self {
            name: name.into(),
            color,
            visible: true,
            locked: false,
            linetype: LineType::default(),
        }
    }

    /// 選択・編集の対象になりうるか。
    #[must_use]
    pub fn is_editable(&self) -> bool {
        self.visible && !self.locked
    }
}

/// レイヤの一覧と現在レイヤ。
///
/// [`EntityStore`](crate::entity::EntityStore) と同様、変更系は `pub(crate)` に絞り
/// [`EditCtx`](crate::command::EditCtx) 経由でしか触れないようにしている。
#[derive(Clone, Debug)]
pub struct LayerTable {
    layers: Vec<Option<Layer>>,
    by_name: BTreeMap<String, LayerId>,
    /// 最後に選ばれたレイヤ。取り消しで消えていることがある（[`Self::current`]）。
    current: LayerId,
}

impl Default for LayerTable {
    fn default() -> Self {
        Self::new()
    }
}

impl LayerTable {
    /// レイヤ `"0"` だけを持つ表を作る。
    #[must_use]
    pub fn new() -> Self {
        let zero = Layer::new("0", AciColor::WHITE);
        let mut by_name = BTreeMap::new();
        by_name.insert(zero.name.clone(), LayerId::ZERO);
        Self {
            layers: vec![Some(zero)],
            by_name,
            current: LayerId::ZERO,
        }
    }

    // ---- 参照系 -----------------------------------------------------------

    /// ID からレイヤを引く。
    #[must_use]
    pub fn get(&self, id: LayerId) -> Option<&Layer> {
        self.layers.get(id.index() as usize)?.as_ref()
    }

    /// 名前から ID を引く。
    #[must_use]
    pub fn by_name(&self, name: &str) -> Option<LayerId> {
        self.by_name.get(name).copied()
    }

    /// `id` のレイヤを `new_name` に改名してよいかを、適用せずに調べる。
    ///
    /// `RenameLayer` コマンドの判定そのもの。レイヤパネルは改名の欄を開いたままにするために、
    /// 適用の前に同じ判定を見る。**判定を 2 か所に写さず、ここに 1 つだけ置く**（Issue #73）。
    /// 名前の空・前後の空白は呼び出し側の方針なのでここでは見ない（`"" ` も、`" A"` も別の名前として通る）。
    ///
    /// - レイヤ `"0"` は改名できない
    /// - 存在しないレイヤは改名できない
    /// - 別のレイヤと同じ名前にはできない（大文字小文字は区別する）。自分自身の名前への改名は通る（何も変わらない）
    ///
    /// # Errors
    ///
    /// 上のいずれかのとき。
    pub fn check_rename(&self, id: LayerId, new_name: &str) -> Result<()> {
        if id == LayerId::ZERO {
            return Err(CadError::NotEditable("レイヤ \"0\" の名前は変更できません"));
        }
        if self.get(id).is_none() {
            return Err(CadError::LayerNotFound);
        }
        if self.by_name(new_name).is_some_and(|other| other != id) {
            return Err(CadError::NotEditable("同名のレイヤが既に存在します"));
        }
        Ok(())
    }

    /// 現在レイヤ。新規に作図した要素はここへ入る。
    ///
    /// 選んだレイヤが取り消しで消えている間は `"0"`。やり直しで同じ ID のまま戻れば
    /// （ID は使い回さない）、また選んだレイヤになる。
    #[must_use]
    pub fn current(&self) -> LayerId {
        self.get(self.current)
            .map_or(LayerId::ZERO, |_| self.current)
    }

    /// 開いたファイルに ymcad の現在レイヤが書いていないときに、現在レイヤにするもの。
    ///
    /// `preferred`、レイヤ `"0"`、ID の小さい順に見て、最初の、描いた線が見えて選べるもの。どれも
    /// 見えないかロックされていれば `"0"`。レイヤ `"0"` を隠したファイルを開いて、本人が選んでいない
    /// レイヤに描いた線が出ないと、理由が分からない（Issue #132）。
    #[must_use]
    pub fn current_on_open(&self, preferred: Option<LayerId>) -> LayerId {
        let first = preferred.into_iter().chain([LayerId::ZERO]);
        first
            .chain(self.iter().map(|(id, _)| id))
            .find(|id| self.get(*id).is_some_and(Layer::is_editable))
            .unwrap_or(LayerId::ZERO)
    }

    /// ID 昇順で走査する。
    pub fn iter(&self) -> impl Iterator<Item = (LayerId, &Layer)> + '_ {
        self.layers.iter().enumerate().filter_map(|(i, l)| {
            let layer = l.as_ref()?;
            let index = u32::try_from(i).ok()?;
            Some((LayerId(index), layer))
        })
    }

    /// レイヤ数。
    #[must_use]
    pub fn len(&self) -> usize {
        self.layers.iter().filter(|l| l.is_some()).count()
    }

    /// 常に `"0"` があるので空にはならない。
    #[must_use]
    pub fn is_empty(&self) -> bool {
        false
    }

    /// エンティティの実効的な色を解決する。
    ///
    /// レイヤが見つからない場合は既定色を返す（描画を止めないため）。
    #[must_use]
    pub fn resolve_color(&self, entity: &Entity) -> AciColor {
        match entity.color {
            ColorSpec::Aci(c) => c,
            ColorSpec::ByLayer => self.get(entity.layer).map_or(AciColor::WHITE, |l| l.color),
        }
    }

    /// エンティティが描画対象か（所属レイヤが表示中か）。
    #[must_use]
    pub fn is_entity_visible(&self, entity: &Entity) -> bool {
        self.get(entity.layer).is_some_and(|l| l.visible)
    }

    /// エンティティが選択・編集の対象か。
    #[must_use]
    pub fn is_entity_editable(&self, entity: &Entity) -> bool {
        self.get(entity.layer).is_some_and(Layer::is_editable)
    }

    /// エンティティの実効的な線種を解決する。
    ///
    /// この試作では線種にエンティティ単位の上書きが無く、常にレイヤから継承する。
    /// レイヤが見つからない場合は既定の線種を返す（描画を止めないため）。
    #[must_use]
    pub fn resolve_linetype(&self, entity: &Entity) -> LineType {
        self.get(entity.layer)
            .map_or(LineType::default(), |l| l.linetype)
    }

    // ---- 変更系（`pub(crate)` — EditCtx からのみ到達可能） ----------------

    /// レイヤを追加する。同名があればその ID を返す。
    pub(crate) fn insert(&mut self, layer: Layer) -> LayerId {
        if let Some(existing) = self.by_name.get(&layer.name) {
            return *existing;
        }
        let index = u32::try_from(self.layers.len()).expect("レイヤ数が u32 を超えました");
        let id = LayerId(index);
        self.by_name.insert(layer.name.clone(), id);
        self.layers.push(Some(layer));
        id
    }

    /// 変更のために可変参照を取る。
    pub(crate) fn get_mut(&mut self, id: LayerId) -> Option<&mut Layer> {
        self.layers.get_mut(id.index() as usize)?.as_mut()
    }

    /// 現在レイヤを切り替える。存在しない ID は無視する。
    pub(crate) fn set_current(&mut self, id: LayerId) {
        if self.get(id).is_some() {
            self.current = id;
        }
    }

    /// レイヤを取り除く。取り除いた中身を返す（Undo で書き戻すため）。
    ///
    /// `by_name` も合わせて更新する。現在レイヤを取り除いた場合は、戻すまで `"0"` が
    /// 現在レイヤになる（[`Self::current`]）。
    ///
    /// # Errors
    ///
    /// 存在しない ID の場合 [`CadError::LayerNotFound`]。
    pub(crate) fn remove(&mut self, id: LayerId) -> Result<Layer> {
        let slot = self
            .layers
            .get_mut(id.index() as usize)
            .ok_or(CadError::LayerNotFound)?;
        let layer = slot.take().ok_or(CadError::LayerNotFound)?;
        self.by_name.remove(&layer.name);
        Ok(layer)
    }

    /// 削除したレイヤを **元の `LayerId` のまま** 書き戻す。`by_name` も復元する。
    ///
    /// # Errors
    ///
    /// スロットが既に使用中の場合 [`CadError::SlotOccupied`]。
    pub(crate) fn restore(&mut self, id: LayerId, layer: Layer) -> Result<()> {
        let index = id.index() as usize;
        if index >= self.layers.len() {
            self.layers.resize(index + 1, None);
        }
        if self.layers[index].is_some() {
            return Err(CadError::SlotOccupied);
        }
        self.by_name.insert(layer.name.clone(), id);
        self.layers[index] = Some(layer);
        Ok(())
    }

    /// レイヤ名を変更し、変更前の名前を返す。`by_name` の整合性はここで保証する。
    ///
    /// 新しい名前が他のレイヤと衝突していないかは呼び出し側（コマンド）の責務。
    pub(crate) fn rename(&mut self, id: LayerId, new_name: impl Into<String>) -> Option<String> {
        let new_name = new_name.into();
        let layer = self.get_mut(id)?;
        let old_name = std::mem::replace(&mut layer.name, new_name.clone());
        self.by_name.remove(&old_name);
        self.by_name.insert(new_name, id);
        Some(old_name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::{Entity, Geometry};
    use crate::geom::{Line, Point2};

    fn entity_on(layer: LayerId) -> Entity {
        Entity::new(
            Geometry::Line(Line::new(Point2::ORIGIN, Point2::new(1.0, 0.0))),
            layer,
        )
    }

    #[test]
    fn new_table_has_layer_zero_as_current() {
        let t = LayerTable::new();
        assert_eq!(t.current(), LayerId::ZERO);
        assert_eq!(t.get(LayerId::ZERO).unwrap().name, "0");
        assert_eq!(t.by_name("0"), Some(LayerId::ZERO));
        assert_eq!(t.len(), 1);
    }

    #[test]
    fn insert_is_idempotent_by_name() {
        let mut t = LayerTable::new();
        let a = t.insert(Layer::new("WALL", AciColor::RED));
        let b = t.insert(Layer::new("WALL", AciColor::WHITE));
        assert_eq!(a, b, "同名レイヤを二重に作らないこと");
        assert_eq!(t.len(), 2);
    }

    #[test]
    fn color_falls_back_to_layer() {
        let mut t = LayerTable::new();
        let wall = t.insert(Layer::new("WALL", AciColor::RED));
        let e = entity_on(wall);
        assert_eq!(t.resolve_color(&e), AciColor::RED);
    }

    #[test]
    fn explicit_color_overrides_layer() {
        let mut t = LayerTable::new();
        let wall = t.insert(Layer::new("WALL", AciColor::RED));
        let mut e = entity_on(wall);
        e.color = ColorSpec::Aci(AciColor(3));
        assert_eq!(t.resolve_color(&e), AciColor(3));
    }

    #[test]
    fn hidden_layer_hides_and_disables_entity() {
        let mut t = LayerTable::new();
        let id = t.insert(Layer::new("HIDDEN", AciColor::WHITE));
        t.get_mut(id).unwrap().visible = false;

        let e = entity_on(id);
        assert!(!t.is_entity_visible(&e));
        assert!(!t.is_entity_editable(&e));
    }

    #[test]
    fn locked_layer_is_visible_but_not_editable() {
        let mut t = LayerTable::new();
        let id = t.insert(Layer::new("LOCKED", AciColor::WHITE));
        t.get_mut(id).unwrap().locked = true;

        let e = entity_on(id);
        assert!(t.is_entity_visible(&e));
        assert!(!t.is_entity_editable(&e));
    }

    #[test]
    fn set_current_ignores_unknown_layer() {
        let mut t = LayerTable::new();
        t.set_current(LayerId(999));
        assert_eq!(t.current(), LayerId::ZERO);
    }

    #[test]
    fn iteration_is_id_order() {
        let mut t = LayerTable::new();
        let a = t.insert(Layer::new("A", AciColor::WHITE));
        let b = t.insert(Layer::new("B", AciColor::WHITE));
        let ids: Vec<_> = t.iter().map(|(id, _)| id).collect();
        assert_eq!(ids, vec![LayerId::ZERO, a, b]);
    }

    #[test]
    fn aci_standard_colors() {
        assert_eq!(AciColor::RED.rgb(), (255, 0, 0));
        assert_eq!(AciColor::WHITE.rgb(), (255, 255, 255));
    }

    /// 10 番から先の色。色相・彩度・明るさのそれぞれが、昔からの表と同じ値になる。
    #[test]
    fn aci_colors_from_ten_on_follow_the_usual_table() {
        let expected = [
            (10, (255, 0, 0)),
            (11, (255, 127, 127)),
            (20, (255, 63, 0)),
            (21, (255, 159, 127)),
            (23, (204, 127, 102)),
            (25, (153, 95, 76)),
            (29, (76, 47, 38)),
            (30, (255, 127, 0)),
            (43, (204, 178, 102)),
            (50, (255, 255, 0)),
            (76, (63, 127, 0)),
            (90, (0, 255, 0)),
            (130, (0, 255, 255)),
            (170, (0, 0, 255)),
            (174, (0, 0, 153)),
            (210, (255, 0, 255)),
            (240, (255, 0, 63)),
            (249, (76, 38, 47)),
            (250, (51, 51, 51)),
            (253, (173, 173, 173)),
            (255, (255, 255, 255)),
        ];
        for (n, rgb) in expected {
            assert_eq!(AciColor(n).rgb(), rgb, "{n} 番");
        }
        for n in 10..250 {
            let (r, g, b) = AciColor(n).rgb();
            assert!(r != g || g != b, "{n} 番が灰色: {r} {g} {b}");
        }
    }

    /// 1677 万色を番号の色にする。同じ色があればその番号、無ければ見た目の近い番号。
    #[test]
    fn nearest_color_is_the_one_that_looks_closest() {
        for n in 1..=u8::MAX {
            let (r, g, b) = AciColor(n).rgb();
            let found = AciColor::nearest(r, g, b);
            assert!(found.0 <= n, "{n} 番: 同じ色なら小さい番号");
            assert_eq!(found.rgb(), (r, g, b), "{n} 番");
        }
        let expected = [
            // 白は 255 番ではなく 7 番（背景に合わせて黒くも白くもなる色）。
            ((255, 255, 255), 7),
            // RGB の距離で測ると、黒は 18 番（暗い赤）、薄い桃色は 254 番（灰色）になる。
            ((0, 0, 0), 250),
            ((255, 190, 184), 21),
            ((68, 68, 68), 250),
            ((205, 32, 39), 242),
            ((255, 215, 0), 40),
        ];
        for ((r, g, b), n) in expected {
            assert_eq!(AciColor::nearest(r, g, b), AciColor(n), "{r} {g} {b}");
        }
    }

    /// アプリの暗い背景。
    const DARK: (u8, u8, u8) = (10, 10, 10);
    const WHITE: (u8, u8, u8) = (255, 255, 255);

    fn contrast_of(a: (u8, u8, u8), b: (u8, u8, u8)) -> f64 {
        contrast(luminance(to_linear(a)), luminance(to_linear(b)))
    }

    /// いちばん使われる 1〜9 番は、暗い背景では番号の色そのもの。青（5 番）は比が 2.3 しかないが、変えない。
    #[test]
    fn the_first_nine_colors_are_untouched_on_a_dark_background() {
        for n in 0..10 {
            assert_eq!(AciColor(n).rgb_on(DARK), AciColor(n).rgb(), "{n} 番");
        }
    }

    #[test]
    fn dark_colors_become_readable_on_a_dark_background() {
        let expected = [
            (16, (167, 52, 52)),
            (18, (155, 63, 63)),
            (178, (76, 76, 199)),
            (250, (93, 93, 93)),
        ];
        for (n, rgb) in expected {
            assert_eq!(AciColor(n).rgb_on(DARK), rgb, "{n} 番");
        }
    }

    /// 沈む色だけが寄り、寄せた色はどれも読める明るさになる。
    #[test]
    fn only_colors_that_sink_into_the_background_are_moved() {
        for (background, first) in [(DARK, 10), (WHITE, 1)] {
            let mut moved = 0;
            for n in first..=u8::MAX {
                let (own, shown) = (AciColor(n).rgb(), AciColor(n).rgb_on(background));
                if contrast_of(own, background) >= READABLE_CONTRAST {
                    assert_eq!(shown, own, "{n} 番は、そのままで読める");
                    continue;
                }
                moved += 1;
                // 255 段階に丸めるので、ちょうどの値から少しだけずれる。
                let contrast = contrast_of(shown, background);
                assert!(contrast > 2.95, "{n} 番: {own:?} → {shown:?} は {contrast}");
            }
            assert!(moved > 30, "{background:?} で {moved} 色しか寄せていない");
        }
    }

    /// 白い背景では、白が黒になる。ほかの明るい色は、色みを保ったまま濃くなる。
    #[test]
    fn light_colors_are_darkened_on_a_white_background() {
        for n in [7, 255] {
            assert_eq!(AciColor(n).rgb_on(WHITE), (0, 0, 0), "{n} 番");
        }
        for n in [1, 5, 6, 8] {
            assert_eq!(AciColor(n).rgb_on(WHITE), AciColor(n).rgb(), "{n} 番");
        }
        let (r, g, b) = AciColor(2).rgb_on(WHITE);
        assert!(r == g && b == 0 && r < 200, "黄: {r} {g} {b}");
        let (r, g, b) = AciColor(4).rgb_on(WHITE);
        assert!(g == b && r == 0 && g < 200, "水色: {r} {g} {b}");
    }

    #[test]
    fn layer_new_defaults_to_continuous_linetype() {
        let l = Layer::new("WALL", AciColor::WHITE);
        assert_eq!(l.linetype, LineType::Continuous);
    }

    #[test]
    fn resolve_linetype_inherits_from_layer_and_falls_back_for_unknown() {
        let mut t = LayerTable::new();
        let id = t.insert(Layer::new("WALL", AciColor::WHITE));
        t.get_mut(id).unwrap().linetype = LineType::Center;

        let e = entity_on(id);
        assert_eq!(t.resolve_linetype(&e), LineType::Center);

        // 存在しないレイヤを指すエンティティでも既定値で落ちること。
        let dangling = entity_on(LayerId(999));
        assert_eq!(t.resolve_linetype(&dangling), LineType::Continuous);
    }

    #[test]
    fn remove_and_restore_roundtrip_preserves_id_and_by_name() {
        let mut t = LayerTable::new();
        let id = t.insert(Layer::new("WALL", AciColor::RED));

        let removed = t.remove(id).unwrap();
        assert!(t.get(id).is_none());
        assert_eq!(t.by_name("WALL"), None);

        t.restore(id, removed).unwrap();
        assert_eq!(t.get(id).unwrap().name, "WALL");
        assert_eq!(t.by_name("WALL"), Some(id));
    }

    #[test]
    fn remove_missing_layer_is_error() {
        let mut t = LayerTable::new();
        assert_eq!(t.remove(LayerId(999)), Err(CadError::LayerNotFound));
    }

    #[test]
    fn current_is_zero_while_the_chosen_layer_is_gone() {
        let mut t = LayerTable::new();
        let id = t.insert(Layer::new("WALL", AciColor::WHITE));
        t.set_current(id);
        assert_eq!(t.current(), id);

        let removed = t.remove(id).unwrap();
        assert_eq!(t.current(), LayerId::ZERO);
        t.restore(id, removed).unwrap();
        assert_eq!(t.current(), id);
    }

    #[test]
    fn restore_into_occupied_slot_is_rejected() {
        let mut t = LayerTable::new();
        assert_eq!(
            t.restore(LayerId::ZERO, Layer::new("DUP", AciColor::WHITE)),
            Err(CadError::SlotOccupied)
        );
    }

    #[test]
    fn rename_updates_by_name_map_consistently() {
        let mut t = LayerTable::new();
        let id = t.insert(Layer::new("WALL", AciColor::WHITE));

        let old = t.rename(id, "STRUCTURE").unwrap();
        assert_eq!(old, "WALL");
        assert_eq!(t.get(id).unwrap().name, "STRUCTURE");
        assert_eq!(t.by_name("WALL"), None);
        assert_eq!(t.by_name("STRUCTURE"), Some(id));
    }

    #[test]
    fn rename_missing_layer_returns_none() {
        let mut t = LayerTable::new();
        assert_eq!(t.rename(LayerId(999), "X"), None);
    }

    #[test]
    fn linetype_default_is_continuous() {
        assert_eq!(LineType::default(), LineType::Continuous);
    }

    #[test]
    fn linetype_labels_are_japanese() {
        assert_eq!(LineType::Continuous.label(), "実線");
        assert_eq!(LineType::Dashed.label(), "破線");
        assert_eq!(LineType::Center.label(), "一点鎖線");
        assert_eq!(LineType::Hidden.label(), "隠線");
    }

    #[test]
    fn linetype_all_contains_every_variant() {
        let all = LineType::all();
        assert!(all.contains(&LineType::Continuous));
        assert!(all.contains(&LineType::Dashed));
        assert!(all.contains(&LineType::Center));
        assert!(all.contains(&LineType::Hidden));
    }

    /// 改名の判定（`check_rename`）。0 と存在しないレイヤと他のレイヤとの衝突だけを断る。
    #[test]
    fn check_rename_refuses_zero_missing_and_taken_names() {
        let mut t = LayerTable::new();
        let a = t.insert(Layer::new("A", AciColor::WHITE));
        let b = t.insert(Layer::new("B", AciColor::WHITE));

        assert!(matches!(
            t.check_rename(LayerId::ZERO, "X"),
            Err(CadError::NotEditable(_))
        ));
        assert!(matches!(
            t.check_rename(LayerId(999), "X"),
            Err(CadError::LayerNotFound)
        ));
        assert!(matches!(
            t.check_rename(a, "B"),
            Err(CadError::NotEditable(_))
        ));
        assert!(
            matches!(t.check_rename(a, "0"), Err(CadError::NotEditable(_))),
            "レイヤ 0 の名前とも衝突する"
        );

        assert!(t.check_rename(a, "A").is_ok(), "自分の名前は通る");
        assert!(t.check_rename(a, "C").is_ok());
        assert!(t.check_rename(a, "b").is_ok(), "大文字小文字は区別する");
        assert!(t.check_rename(a, "B ").is_ok(), "前後の空白も名前の一部");
        assert!(t.check_rename(a, "").is_ok(), "空は呼び出し側の方針");
        assert_eq!(t.get(b).unwrap().name, "B", "調べるだけで何も変えない");
    }
}
