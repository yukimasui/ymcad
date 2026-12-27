//! 形は読めても、ymcad では表せない見た目（ADR-0070 の決定 10）。
//!
//! 図形ごとの線種・線の太さ・厚み・透過は、持つ所が無いので落ちる。1677 万色と、ymcad に無いレイヤの線種は、
//! 近いものにする。形は出ているので気づきにくい。種類ごとに行を分けると長くなるので、1 行で知らせる。

use std::collections::HashMap;

use super::linetype::Linetypes;
use super::lost::Lost;
use super::{parse_f64_pair, LayerRecord, Pair};
use crate::geom::tolerance::is_zero_len;
use crate::layer::{lab, squared_distance, AciColor, LineType};

/// 指定の無い線の太さ（370 の単位は 1/100 mm）。多くの CAD の既定が 0.25 mm。
const DEFAULT_LINEWEIGHT: i32 = 25;

/// 決めていないのと同じ線の太さを、既定の太さにそろえる。
///
/// 負の値は、決まった太さが無いという印。0（いちばん細い線）も、全部のレイヤや図形に書く CAD が多く、
/// 別の太さとして数えると、太さを使っていない図面でも、上書きの前に毎回聞くことになる。
fn effective_lineweight(lineweight: i32) -> i32 {
    match lineweight {
        ..=0 => DEFAULT_LINEWEIGHT,
        _ => lineweight,
    }
}

/// 1677 万色の指定（420）を直した番号の色と、違う色になったか。値を読めなければ `None`。
///
/// いちばん近い番号にする。ただし、黒は 7 番（画面では白、紙では黒）にする。
pub(super) fn true_color(value: &str) -> Option<(AciColor, bool)> {
    // 上の 8 bit は色ではない（符号つきで書く CAD では、負の値になる）。
    let rgb = value.parse::<i64>().ok()? & 0xFF_FFFF;
    let [_, r, g, b] = u32::try_from(rgb).ok()?.to_be_bytes();
    let rgb = (r, g, b);
    let nearest = AciColor::nearest(r, g, b);
    let color = if is_black(rgb, nearest) {
        AciColor::WHITE
    } else {
        nearest
    };
    Some((color, color.rgb() != rgb))
}

/// 黒か。`nearest` は、いちばん近い番号の色。
///
/// 番号の色に黒は無い。いちばん暗い灰色（250 番）にすると、黒で描いた壁や図枠が、暗い画面に沈んで
/// 見えない。そこで、250 番より暗い灰色のほうが `nearest` より近い色は、黒とみなす。
fn is_black(rgb: (u8, u8, u8), nearest: AciColor) -> bool {
    let color = lab(rgb);
    let [darkest, ..] = lab(AciColor(250).rgb());
    // 250 番より暗い灰色のうち、いちばん近いものは、同じ明るさのもの。
    let [lightness, ..] = color;
    let gray = [lightness, 0.0, 0.0];
    let nearest = lab(nearest.rgb());
    lightness < darkest && squared_distance(color, gray) < squared_distance(color, nearest)
}

/// 図形 1 つに書いてあった、そのままでは持てない見た目。
#[derive(Default)]
pub(super) struct OwnLooks {
    /// 線種（6）の名前。レイヤやブロックに従うものは `None`。
    linetype: Option<String>,
    /// 線の太さ（370）。レイヤやブロックに従うものは `None`。
    lineweight: Option<i32>,
    /// 厚み（39）がある。
    is_thick: bool,
    /// 透けて見える（440）。レイヤやブロックに従うものは含まない。
    is_transparent: bool,
    /// 線種の尺度（48）が、図面全体の尺度のままでない。
    is_scaled: bool,
    /// ポリラインの太さの、いちばん太い所。
    pub width: f64,
    /// 色の指定（420）を、近い番号の色にした。
    pub is_recolored: bool,
    /// 色が BYBLOCK。
    pub is_byblock: bool,
    /// 文字の見た目。[`TextLook`] ごとに 1 桁。
    text: u8,
}

/// 文字の図形では表せない、文字の見た目。
///
/// フォントは入れない。どの文字にもフォントの名前があり、数えると、文字のある図面では毎回聞くことになる。
#[derive(Clone, Copy)]
pub(super) enum TextLook {
    /// 途中で変わる書式。
    Mixed,
    /// 傾けた字。
    Slanted,
    /// 下線・上線・取り消し線。
    Lined,
    /// 裏返した字。
    Flipped,
    /// 背景の塗りと枠。
    Boxed,
    /// 段組み。
    Columns,
}

/// [`TextLook`] の、人に見せる名前。並びも同じ。
const TEXT_LOOKS: [&str; 6] = [
    "文字の途中で変わる書式",
    "文字の傾き",
    "文字の下線など",
    "文字の裏返し",
    "文字の背景や枠",
    "文字の段組み",
];

impl OwnLooks {
    pub(super) fn add_text(&mut self, look: TextLook) {
        self.text |= 1 << look as u8;
    }

    /// 線の見た目を忘れる。文字は、元の CAD でも、線種によらず実線で描く。
    pub(super) fn forget_line(&mut self) {
        self.linetype = None;
        self.lineweight = None;
        self.is_scaled = false;
    }

    /// 図形の属性を 1 つ受け取る。見た目に関係しないものは捨てる。
    ///
    /// 値を読めないものは、書いていないのと同じに扱う。見た目のために、開けないファイルを増やさない。
    pub(super) fn take(&mut self, p: Pair<'_>) {
        match p.code {
            6 => {
                let follows = ["", "BYLAYER", "BYBLOCK"];
                let follows = follows
                    .iter()
                    .any(|name| p.value.eq_ignore_ascii_case(name));
                self.linetype = (!follows).then(|| p.value.to_owned());
            }
            370 => {
                let lineweight = p.value.parse().ok().filter(|weight| *weight >= 0);
                self.lineweight = lineweight.map(effective_lineweight);
            }
            39 => {
                let thickness = parse_f64_pair(p).unwrap_or(0.0);
                self.is_thick = thickness.is_finite() && !is_zero_len(thickness);
            }
            48 => {
                let scale = parse_f64_pair(p).unwrap_or(1.0);
                self.is_scaled = scale.is_finite() && !is_zero_len(scale - 1.0);
            }
            440 => {
                // 上の 8 bit が 2 なら、下の 8 bit が濃さ（255 は透けない）。ほかは、レイヤかブロックに従う。
                let [how, .., opacity] = p.value.parse().unwrap_or(0_u32).to_be_bytes();
                self.is_transparent = how == 2 && opacity != u8::MAX;
            }
            _ => {}
        }
    }
}

/// 表せなかった見た目の数。
#[derive(Default)]
pub(super) struct Looks {
    linetype_table: Linetypes,
    /// 図形ごとの線種の名前 → もう調べた、いちばん近い線種。同じ名前が、図形の数だけ出てくる。
    known_linetypes: HashMap<String, LineType>,
    /// レイヤの名前 → 線種と線の太さ。図形ごとの指定が、レイヤと違うかを見る。
    layers: HashMap<String, (LineType, i32)>,
    linetypes: usize,
    lineweights: usize,
    layer_lineweights: usize,
    wide: usize,
    thick: usize,
    transparent: usize,
    scaled: usize,
    recolored: usize,
    byblock: usize,
    layer_linetypes: usize,
    broken_layers: usize,
    texts: [usize; TEXT_LOOKS.len()],
}

impl Looks {
    pub(super) fn new(linetype_table: Linetypes) -> Self {
        Self {
            linetype_table,
            ..Self::default()
        }
    }

    /// レイヤ 1 枚を数えて、線種を返す。図形を数える前に、全部のレイヤを数えること。
    pub(super) fn count_layer(&mut self, layer: &LayerRecord) -> LineType {
        let (linetype, is_replaced) = self.linetype_table.nearest(&layer.linetype);
        self.layer_linetypes += usize::from(is_replaced);
        self.recolored += usize::from(layer.is_recolored);
        self.broken_layers += usize::from(layer.is_broken);
        let lineweight = effective_lineweight(layer.lineweight);
        self.layer_lineweights += usize::from(lineweight != DEFAULT_LINEWEIGHT);
        self.layers
            .insert(layer.name.clone(), (linetype, lineweight));
        linetype
    }

    /// `layer` にある図形 1 つを数える。`is_byblock_shown` は、BYBLOCK と書いてあれば、そのとおりに置いた側の
    /// 色で描かれるか。
    ///
    /// レイヤの線種・線の太さと同じ指定は、落ちても見た目が変わらないので数えない。
    pub(super) fn count(&mut self, own: &OwnLooks, layer: &str, is_byblock_shown: bool) {
        if own.linetype.is_some() || own.lineweight.is_some() || own.is_scaled {
            let of_layer = self.layers.get(layer).copied();
            let (linetype, lineweight) =
                of_layer.unwrap_or((LineType::Continuous, DEFAULT_LINEWEIGHT));
            let mut shown = linetype;
            if let Some(name) = &own.linetype {
                shown = self.linetype(name);
                self.linetypes += usize::from(shown != linetype);
            }
            // 実線に、尺度は関係ない。
            self.scaled += usize::from(own.is_scaled && shown != LineType::Continuous);
            let differs = own.lineweight.is_some_and(|weight| weight != lineweight);
            self.lineweights += usize::from(differs);
        }
        self.thick += usize::from(own.is_thick);
        self.transparent += usize::from(own.is_transparent);
        self.wide += usize::from(own.width > 0.0);
        self.recolored += usize::from(own.is_recolored);
        self.byblock += usize::from(own.is_byblock && !is_byblock_shown);
        if own.text != 0 {
            for (look, count) in self.texts.iter_mut().enumerate() {
                *count += usize::from(own.text & (1 << look) != 0);
            }
        }
    }

    /// 図形ごとの線種の名前 `name` に、いちばん近い線種。
    fn linetype(&mut self, name: &str) -> LineType {
        if let Some(known) = self.known_linetypes.get(name) {
            return *known;
        }
        let (nearest, _) = self.linetype_table.nearest(name);
        self.known_linetypes.insert(name.to_owned(), nearest);
        nearest
    }

    /// 上書きすると、元のファイルから消えるもの。多い順。
    pub(super) fn lost(&self) -> Vec<Lost> {
        let all = [
            ("図形ごとの線種", self.linetypes),
            ("図形ごとの線の太さ", self.lineweights),
            ("レイヤの線の太さ", self.layer_lineweights),
            ("ポリラインの太さ", self.wide),
            ("厚み", self.thick),
            ("透過", self.transparent),
            ("図形ごとの線種の尺度", self.scaled),
        ];
        let texts = TEXT_LOOKS.into_iter().zip(self.texts);
        let some = all.into_iter().chain(texts).filter(|(_, count)| *count > 0);
        let mut lost: Vec<Lost> = some.map(|(name, count)| Lost::look(name, count)).collect();
        lost.sort_by_key(|l| std::cmp::Reverse(l.count));
        lost
    }

    /// 開いたときの知らせ。全部を表せていれば `None`。
    pub(super) fn warning(&self) -> Option<String> {
        let lost = self.lost();
        let lost = lost.iter().map(|l| format!("{} {} 件", l.name, l.count));
        // 近いものにして残したもの。
        let replaced = [
            ("1677 万色", self.recolored, "255 色のうち近い色"),
            ("ブロックに従う色", self.byblock, "レイヤの色"),
            ("レイヤの線種", self.layer_linetypes, "近い線種"),
            ("読めないレイヤの色か状態", self.broken_layers, "既定のもの"),
        ];
        let replaced = replaced
            .into_iter()
            .filter(|(_, count, _)| *count > 0)
            .map(|(name, count, with)| format!("{name} {count} 件（{with}にしました）"));
        let all: Vec<String> = lost.chain(replaced).collect();
        (!all.is_empty()).then(|| format!("見た目の一部は表せません: {}", all.join("、")))
    }
}
