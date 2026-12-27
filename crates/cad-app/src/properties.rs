//! プロパティパネルの中身を決める純粋な関数（Issue #31 段階 1・2）。
//!
//! egui に依存しない。図形から「表示項目の一覧」を作り、選択から「種類ごとの件数と
//! 共通のレイヤ」の要約を作る。描くのは `properties_panel.rs`。
//!
//! # 角度は度で表示する
//!
//! 図形は角度を rad で持つが、表示は度（設計原則 6: 式の中の角度は度、に合わせる）。
//! 計算で求める角度（線分・作図線の向き）と持っている角度（円弧の開始・終了、
//! インスタンスの回転）は、見た目をそろえるためどれも `[0, 360)` に正規化して出す。
//! 掃引角だけは `(0, 360]` で、1 周の円弧は `360` と出る。
//!
//! # 要約のキャッシュ
//!
//! 全選択（Ctrl+A）で 1 万図形を選んでも、フレームごとに 1 万個を数え直さない。
//! 要約は図面の版番号と選択の版番号（[`Selection::revision`]）をキーに作り直す。

use std::collections::BTreeSet;

use cad_core::component::DefinitionTable;
use cad_core::geom::tolerance::{is_zero_len, wrap_signed};
use cad_core::geom::{Hatch, HatchFill, Segment};
use cad_core::layer::Layer;
use cad_core::{DimShape, Document, EntityId, Geometry, LayerId};

use crate::hatch_patterns::HatchPattern;
use crate::properties_edit::{display_value, Field, Toggle, MIXED_VALUE};
use crate::selection::Selection;
use crate::selection_totals::{area_of, Totals};
use crate::unseen;

/// 何も選んでいないときの案内。
pub const EMPTY_NOTE: &str = "図形を選ぶと、ここに値が出ます";
/// コマンド実行中（選択待ちを含む）の案内。パネルは表示だけになる。
///
/// Esc で中断すると選択も外れる（`Session::cancel`）。「Esc を押せば変えられる」と読んで
/// 選び直しになる人が出ないよう、そう書いておく。
pub const BUSY_NOTE: &str =
    "コマンド実行中は変更できません（終えるか Esc で中断。中断すると選択も外れます）";
/// グリップを掴んでいる間の案内。グリップの Esc は掴みだけを取り消し、選択は残る
/// （`Session::cancel`。Issue #30 段階 1 の操作レビュー 1）。
pub const GRIP_BUSY_NOTE: &str =
    "グリップで編集中は変更できません（クリックで確定、Esc で取り消し。選択は残ります）";
/// レイヤへの移動（`MoveEntitiesToLayer`）の名前。パネルから返るコマンドを見分けるのに使う。
pub const MOVE_TO_LAYER_COMMAND: &str = "LAYER_MOVE_ENTITIES";
/// 選択がまたぐレイヤが 1 つに決まらないときの、ドロップダウンの表示。
pub const MIXED_LAYER: &str = "（複数）";
/// 複数選択のとき、個々の値は出さない旨の案内。
pub const MULTI_NOTE: &str = "複数選択のため、共通の項目（レイヤ）だけ出しています";

/// 図形の種類（パネルでの表示順でもある）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Line,
    Circle,
    Arc,
    Polyline,
    Xline,
    Instance,
    Text,
    Dimension,
    Hatch,
}

impl Kind {
    /// 画面に出す名前。
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Line => "線分",
            Self::Circle => "円",
            Self::Arc => "円弧",
            Self::Polyline => "ポリライン",
            Self::Xline => "作図線",
            Self::Instance => "配置",
            Self::Text => "文字",
            Self::Dimension => "寸法",
            Self::Hatch => "塗り",
        }
    }
}

/// 図形の種類。
#[must_use]
pub fn kind_of(geom: &Geometry) -> Kind {
    match geom {
        Geometry::Line(_) => Kind::Line,
        Geometry::Circle(_) => Kind::Circle,
        Geometry::Arc(_) => Kind::Arc,
        Geometry::Polyline(_) => Kind::Polyline,
        Geometry::Xline(_) => Kind::Xline,
        Geometry::Instance(_) => Kind::Instance,
        Geometry::Text(_) => Kind::Text,
        Geometry::Dimension(_) => Kind::Dimension,
        Geometry::Hatch(_) => Kind::Hatch,
    }
}

/// 項目の編集のしかた（Issue #31 段階 2）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Editor {
    /// 数値（`DragValue`）。値はいま表示している値（角度は `[0, 360)` の度）。
    Number(Field, f64),
    /// はい・いいえ（チェックボックス）。
    Toggle(Toggle, bool),
}

/// 表示項目 1 行。
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// 項目名（`始点 X` など）。
    pub label: &'static str,
    /// 表示用に整えた値。
    pub value: String,
    /// 編集できる項目なら、その編集のしかた。`None` なら表示だけ（中点・直径など）。
    pub editor: Option<Editor>,
}

impl Item {
    /// 表示だけの項目。
    fn new(label: &'static str, value: String) -> Self {
        Self {
            label,
            value,
            editor: None,
        }
    }

    /// 数値で編集できる項目。表示は [`display_value`]（角度は度に `°` を付ける）。
    fn number(
        label: &'static str,
        geom: &Geometry,
        field: Field,
        write: fn(f64) -> String,
    ) -> Self {
        let v = display_value(geom, field).unwrap_or(f64::NAN);
        let value = if v == MIXED_VALUE {
            MIXED_LAYER.to_owned()
        } else if field == Field::TextWrapWidth {
            fmt_wrap(v, write)
        } else if field == Field::DimDecimals {
            format!("{v:.0}")
        } else if field.is_angle() {
            fmt_deg(v, write)
        } else {
            write(v)
        };
        Self {
            label,
            value,
            editor: Some(Editor::Number(field, v)),
        }
    }

    /// はい・いいえで編集できる項目。
    fn toggle(label: &'static str, toggle: Toggle, value: bool) -> Self {
        Self {
            label,
            value: yes_no(value),
            editor: Some(Editor::Toggle(toggle, value)),
        }
    }
}

/// [`fmt_num`] で見える、いちばん小さな差。画面で読んだ値を打ち直すと、これだけずれうる。
pub const SHOWN_STEP: f64 = 0.0001;

/// 数値を小数点以下 `digits` 桁で表示する。丸めて 0 になる負の値に、`-` は付けない。
///
/// 画面に出す長さ・角度・座標は、どれもこれか、これを使う書き方（[`fmt_num`]・[`fmt_short`]・[`fmt_compact`]・
/// [`fmt_turn`] など）で書く。
#[must_use]
pub fn fmt_fixed(v: f64, digits: usize) -> String {
    let s = format!("{v:.digits$}");
    match s.strip_prefix('-') {
        Some(zero) if zero.chars().all(|c| matches!(c, '0' | '.')) => zero.to_owned(),
        _ => s,
    }
}

/// 数値を小数点以下 4 桁で表示する（ステータスバーの座標と同じ）。
#[must_use]
pub fn fmt_num(v: f64) -> String {
    fmt_fixed(v, 4)
}

/// 文の中に書く数値。[`fmt_num`] の末尾の 0 を落とす（`10.0000` → `10`、`2.5000` → `2.5`）。
///
/// 4 桁に丸めると 0 になる小さな値は、0 と見分けられるように丸めずに書く。ただし、計算の丸めの分だけ 0 から
/// ずれた値（[`is_zero_len`]。真横を指した角度の `-0.00000000000005` など）は 0 と書く。
#[must_use]
pub fn fmt_short(v: f64) -> String {
    let s = fmt_num(v);
    match s.trim_end_matches('0').trim_end_matches('.') {
        "0" if !is_zero_len(v) => v.to_string(),
        short => short.to_owned(),
    }
}

/// 「〜以上（以下）にしてください」と言うときの、正の値。言われた値をそのまま打っても通るように、下限なら
/// 切り上げ、上限なら切り下げる（四捨五入だと、範囲の外の値を案内してしまう）。
#[must_use]
pub fn fmt_limit(v: f64, limit: Limit) -> String {
    /// [`fmt_num`] で書ける、いちばん細かい差。
    const STEP: f64 = 0.0001;
    let is_allowed = |text: &str| {
        text.parse::<f64>().is_ok_and(|told| match limit {
            Limit::Least => told >= v,
            Limit::Most => told <= v && told > 0.0,
        })
    };
    let step = match limit {
        Limit::Least => STEP,
        Limit::Most => -STEP,
    };
    let told = [fmt_short(v), fmt_short(v + step)];
    // どちらも外れるのは、4 桁では書けない小さな値か、足しても変わらない大きな値。丸めずに書く。
    let told = told.into_iter().find(|text| is_allowed(text));
    told.unwrap_or_else(|| v.to_string())
}

/// 範囲のどちらの端か。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Limit {
    /// 下限。
    Least,
    /// 上限。
    Most,
}

/// [`fmt_num`] の末尾の 0 を落とす。[`fmt_short`] と違い、0 と見分けられない値は 0 と書く。計算の丸めで
/// 0 からわずかにずれた座標に使う（回した図形の座標が `0.00000000000001` になると読めない）。
#[must_use]
pub fn fmt_trimmed(v: f64) -> String {
    let s = fmt_num(v);
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// [`fmt_short`] で長くなりすぎる値は、指数で表す。幅の決まった欄とプロンプトに使う（`1` の後に 0 が
/// 300 個並ぶと、画面の外まで広がる）。
#[must_use]
pub fn fmt_compact(v: f64) -> String {
    const MAX_CHARS: usize = 12;
    let short = fmt_short(v);
    if short.chars().count() <= MAX_CHARS {
        return short;
    }
    let long = format!("{v:.3e}");
    match long.split_once('e') {
        Some((digits, power)) => {
            let digits = digits.trim_end_matches('0').trim_end_matches('.');
            format!("{digits}e{power}")
        }
        None => long,
    }
}

/// 回した角度 [rad] を、-180° より大きく 180° までの度で書く。`45°`。4 桁に丸めて `-180` になるなら `180°`。
///
/// 座標が大きいほど、カーソルの向きの丸めの誤差は大きい（座標 100 万で長さ 1 なら 10 億分の 7 度ほど）。値の
/// 大きさでは見分けられないので、小さな値も [`fmt_trimmed`] で丸める。
#[must_use]
pub fn fmt_turn(rad: f64) -> String {
    let text = fmt_trimmed(wrap_signed(rad).to_degrees());
    let text = if text == "-180" { "180" } else { &text };
    format!("{text}°")
}

/// 度の値を `45.0000°` の形で表示する（正規化はしない）。数の書き方は `write`。
fn fmt_deg(deg: f64, write: fn(f64) -> String) -> String {
    format!("{}°", write(deg))
}

/// 面積を計算できない図形の、面積の欄に出す文字。
pub const TOO_COMPLEX: &str = "形が細かすぎて計算できません";

/// 折り返さない文字の、折り返しの幅の欄に出す文字。
pub const NO_WRAP: &str = "なし";

/// 折り返しの幅。0 は「折り返さない」。
#[must_use]
pub fn fmt_wrap(v: f64, write: fn(f64) -> String) -> String {
    if v > 0.0 {
        write(v)
    } else {
        NO_WRAP.to_owned()
    }
}

/// 円弧の区間の数と半径。`4（半径 10）`、半径がそろっていなければ `3（半径 5〜20）`。
/// 円弧が無ければ `None`。
///
/// そろっているかは画面に出る文字で比べる（計算の丸めでずれただけの半径を分けない）。
fn arcs_text(radii: impl Iterator<Item = f64>) -> Option<String> {
    let none = (0_usize, f64::INFINITY, 0.0_f64);
    let (count, min, max) = radii.fold(none, |(n, lo, hi), r| (n + 1, lo.min(r), hi.max(r)));
    let (lo, hi) = (fmt_radius(min), fmt_radius(max));
    let radius = if lo == hi { lo } else { format!("{lo}〜{hi}") };
    (count > 0).then(|| format!("{count}（半径 {radius}）"))
}

/// 円弧の区間の半径。平らな円弧ほど桁が際限なく増えるので、長くなるものは `1.0e14` のように書く。
fn fmt_radius(r: f64) -> String {
    /// これ以上の半径の円弧は、図面の中ではまっすぐに見える。
    const NEARLY_STRAIGHT: f64 = 1e8;
    if r < NEARLY_STRAIGHT {
        fmt_short(r)
    } else {
        format!("{r:.1e}")
    }
}

fn yes_no(b: bool) -> String {
    if b { "はい" } else { "いいえ" }.to_owned()
}

/// 図形 1 つの表示項目。種類ごとに要る項目だけを出す（Issue #31 の計画の表）。
///
/// 計画の表の「編集」列の項目には [`Editor`] が付く。角度は表示も編集も度。
#[must_use]
pub fn items(geom: &Geometry, defs: &DefinitionTable) -> Vec<Item> {
    items_with(geom, defs, fmt_num)
}

/// [`items`] の、数の書き方を `write` にしたもの。
#[must_use]
pub fn items_with(geom: &Geometry, defs: &DefinitionTable, write: fn(f64) -> String) -> Vec<Item> {
    use Field as F;
    let num = |label, field| Item::number(label, geom, field, write);
    match geom {
        Geometry::Line(l) => {
            let mid = l.midpoint();
            vec![
                num("始点 X", F::LineStartX),
                num("始点 Y", F::LineStartY),
                num("終点 X", F::LineEndX),
                num("終点 Y", F::LineEndY),
                num("長さ", F::LineLength),
                num("角度", F::LineAngle),
                Item::new("中点 X", write(mid.x)),
                Item::new("中点 Y", write(mid.y)),
            ]
        }
        Geometry::Circle(c) => {
            let mut rows = vec![
                num("中心 X", F::CenterX),
                num("中心 Y", F::CenterY),
                num("半径", F::Radius),
                Item::new("直径", write(c.radius * 2.0)),
                Item::new("円周", write(std::f64::consts::TAU * c.radius)),
            ];
            rows.extend(area_item(geom, write));
            rows
        }
        Geometry::Arc(a) => vec![
            num("中心 X", F::CenterX),
            num("中心 Y", F::CenterY),
            num("半径", F::Radius),
            num("開始角", F::ArcStart),
            num("終了角", F::ArcEnd),
            Item::new("掃引角", fmt_deg(a.sweep().to_degrees(), write)),
            Item::new("弧長", write(a.length())),
        ],
        Geometry::Polyline(p) => {
            // 頂点数は表示だけ（ADR-0040。束縛が頂点を添字で指すため、数は変えない）。
            let mut v = vec![Item::new("頂点数", p.vertex_count().to_string())];
            // 直線だけのポリラインには出さない（ほとんどの図形で 0 の行が増えるだけになる）。
            let radii = p.segments().filter_map(|s| match s {
                Segment::Arc(a) => Some(a.radius()),
                Segment::Line(_) => None,
            });
            if let Some(arcs) = arcs_text(radii) {
                v.push(Item::new("円弧の区間", arcs));
            }
            if display_value(geom, F::CornerRadius).is_some() {
                v.push(num("角の半径", F::CornerRadius));
            }
            // 閉じた形になるときだけ変えられる（PLINE の「閉じる」と同じ約束）。
            v.push(if p.can_close() {
                Item::toggle("閉じ", Toggle::Closed, p.closed)
            } else {
                Item::new("閉じ", yes_no(p.closed))
            });
            v.push(Item::new("長さ", write(p.length())));
            v.extend(area_item(geom, write));
            v
        }
        Geometry::Xline(_) => vec![
            num("通過点 X", F::XlineX),
            num("通過点 Y", F::XlineY),
            num("角度", F::XlineAngle),
        ],
        Geometry::Instance(i) => {
            let name = defs
                .get(i.definition)
                .map_or_else(|| "（定義が見つかりません）".to_owned(), |d| d.name.clone());
            vec![
                Item::new("定義", name),
                num("基点 X", F::BaseX),
                num("基点 Y", F::BaseY),
                num("回転", F::Rotation),
                num("倍率", F::Scale),
                Item::toggle("反転", Toggle::Flipped, i.placement.flipped),
            ]
        }
        // 中身は `properties_text.rs`、矢印の形と値の書き方は `properties_dimension.rs` が出す。
        Geometry::Dimension(d) => {
            let mut rows = vec![
                Item::new("種類", dimension_kind(&d.shape).to_owned()),
                Item::new("測った値", d.value_text()),
            ];
            let is_angle = matches!(d.shape, DimShape::Angular { .. });
            let fields = DIMENSION_FIELDS.into_iter();
            // 角度には倍率を掛けない。
            let fields = fields.filter(|(_, f)| !(is_angle && *f == F::DimFactor));
            rows.extend(fields.map(|(label, field)| num(label, field)));
            rows
        }
        Geometry::Hatch(h) => {
            let mut rows = vec![Item::new("模様", hatch_kind(h))];
            if h.pattern().is_some() {
                rows.push(num("角度", F::HatchAngle));
                rows.push(num("間隔", F::HatchSpacing));
            }
            rows.extend(area_item(geom, write));
            rows.push(Item::new("周の長さ", write(h.perimeter())));
            rows
        }
        // 中身と揃えは `properties_text.rs` が出す。
        Geometry::Text(_) => vec![
            num("位置 X", F::TextX),
            num("位置 Y", F::TextY),
            num("高さ", F::TextHeight),
            num("角度", F::TextAngle),
            num("幅の倍率", F::TextWidthFactor),
            num("行送り", F::TextLineSpacing),
            num("折り返し", F::TextWrapWidth),
        ],
    }
}

/// 面積の行。閉じていない図形には無い。
fn area_item(geom: &Geometry, write: fn(f64) -> String) -> Option<Item> {
    let area = area_of(geom)?;
    let value = area.map_or_else(|_| TOO_COMPLEX.to_owned(), write);
    Some(Item::new("面積", value))
}

/// 塗りの模様の名前。表に無い模様なら、線の向きの数で言う。
fn hatch_kind(hatch: &Hatch) -> String {
    match (HatchPattern::of(hatch), &hatch.fill) {
        (Some(pattern), _) => pattern.name().to_owned(),
        (None, HatchFill::Lines(lines)) => format!("線（{} 方向）", lines.len()),
        (None, HatchFill::Solid) => String::new(),
    }
}

/// 寸法の数値の項目。大きさは紙の上の mm で、図面の上では尺度を掛ける。
pub const DIMENSION_FIELDS: [(&str, Field); 5] = [
    ("文字の高さ", Field::DimTextHeight),
    ("矢印の大きさ", Field::DimArrowSize),
    ("尺度 1:", Field::DimScale),
    ("小数の桁", Field::DimDecimals),
    ("値の倍率", Field::DimFactor),
];

/// 寸法の種類の名前。
fn dimension_kind(shape: &DimShape) -> &'static str {
    match shape {
        DimShape::Linear { .. } => "長さ",
        DimShape::Radius { .. } => "半径",
        DimShape::Diameter { .. } => "直径",
        DimShape::Angular { .. } => "角度",
    }
}

/// レイヤの選択肢に出す名前。ロック・非表示のレイヤは印を付ける
/// （そこへ移すと選択から外れる。選べるが、気づけるように）。
#[must_use]
pub fn layer_label(layer: &Layer) -> String {
    match (layer.locked, !layer.visible) {
        (false, false) => layer.name.clone(),
        (true, false) => format!("{}（ロック中）", layer.name),
        (false, true) => format!("{}（非表示）", layer.name),
        (true, true) => format!("{}（ロック中・非表示）", layer.name),
    }
}

/// 図形を `layer` へ移した結果、選択から外れたときの案内。
///
/// ロック・非表示のレイヤにある図形は選べない（選択の規則）ので、移すと選択が空になる。
/// パネルが黙って空の表示に戻ると、移せたのか取り消されたのか分からない。移し先の名前と、
/// 外れる理由（ロックなら編集できない、非表示なら画面から消える）を言う。
#[must_use]
pub fn moved_out_note(count: usize, layer: &Layer) -> String {
    let why = match (layer.locked, !layer.visible) {
        (true, false) => "ロック中のレイヤなので",
        (false, true) => "非表示のレイヤなので画面から消え、",
        (true, true) => "ロック中かつ非表示のレイヤなので画面から消え、",
        (false, false) => "",
    };
    format!(
        "{count} 個を「{}」へ移しました。{why}選択から外れます（U で戻せます）",
        layer.name
    )
}

/// 図形をほかのレイヤへ移したときの案内。現在レイヤが替わっていないことも言う。
#[must_use]
pub fn moved_note(count: usize, dest: &str, current: &str) -> String {
    let moved = format!("{count} 個を「{dest}」へ移しました");
    if dest == current {
        moved
    } else {
        format!("{moved}。現在レイヤは「{current}」のままです")
    }
}

/// 選択した図形のレイヤ。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommonLayer {
    /// 全部が同じレイヤ。
    One(LayerId),
    /// 2 つ以上のレイヤにまたがる。
    Mixed,
}

/// 選択の要約。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Summary {
    /// 図面に実在する選択の数。
    pub total: usize,
    /// 種類ごとの件数（`Kind` の順、0 件の種類は含まない）。
    pub kinds: Vec<(Kind, usize)>,
    /// 共通のレイヤ。何も選んでいなければ `None`。
    pub layer: Option<CommonLayer>,
    /// 2 個以上が、どれも同じグループの一員なら、その名前。
    pub group: Option<String>,
    /// 塗りだけを選んでいて、どれも同じ模様なら、その模様。
    pub pattern: Option<HatchPattern>,
    /// 長さと面積の合計（ステータスバーに出す）。
    pub totals: Totals,
}

impl Summary {
    /// 種類ごとの件数を `線分 3、円 2` の形にする。
    #[must_use]
    pub fn kinds_text(&self) -> String {
        self.kinds
            .iter()
            .map(|(k, n)| format!("{} {n}", k.label()))
            .collect::<Vec<_>>()
            .join("、")
    }
}

/// 選択を要約する。図面に無い ID は数えない。
#[must_use]
pub fn summarize(doc: &Document, selection: &Selection) -> Summary {
    let mut counts = [0usize; 9];
    let mut layer: Option<CommonLayer> = None;
    let mut total = 0;
    let mut groups = BTreeSet::new();
    let mut totals = Totals::default();
    for id in selection.iter() {
        let Some(e) = doc.entities().get(id) else {
            continue;
        };
        total += 1;
        groups.insert(e.group);
        totals.add(&e.geom);
        counts[kind_of(&e.geom) as usize] += 1;
        layer = Some(match layer {
            None => CommonLayer::One(e.layer),
            Some(CommonLayer::One(l)) if l == e.layer => CommonLayer::One(l),
            Some(_) => CommonLayer::Mixed,
        });
    }
    let kinds: Vec<_> = [
        Kind::Line,
        Kind::Circle,
        Kind::Arc,
        Kind::Polyline,
        Kind::Xline,
        Kind::Instance,
        Kind::Text,
        Kind::Dimension,
        Kind::Hatch,
    ]
    .into_iter()
    .zip(counts)
    .filter(|(_, n)| *n > 0)
    .collect();
    let group = match groups.first() {
        Some(Some(id)) if groups.len() == 1 && total > 1 => doc.groups().get(*id),
        _ => None,
    };
    let is_hatch = matches!(kinds[..], [(Kind::Hatch, _)]);
    Summary {
        total,
        kinds,
        layer,
        group: group.map(|g| g.name.clone()),
        pattern: is_hatch.then(|| common_pattern(doc, selection)).flatten(),
        totals,
    }
}

/// 選んでいる塗りが、どれも同じ模様なら、その模様。
fn common_pattern(doc: &Document, selection: &Selection) -> Option<HatchPattern> {
    let shapes = selection.iter().filter_map(|id| doc.entities().get(id));
    let mut patterns = shapes.map(|e| match &e.geom {
        Geometry::Hatch(h) => HatchPattern::of(h),
        _ => None,
    });
    let first = patterns.next()??;
    patterns.all(|p| p == Some(first)).then_some(first)
}

/// 要約のキャッシュ。図面の版番号と選択の版番号が変わったときだけ作り直す。
#[derive(Debug, Default)]
pub struct SummaryCache {
    key: Option<(u64, u64)>,
    summary: Summary,
    /// 作り直した回数（キャッシュが効いていることをテストで確かめる）。
    #[cfg(test)]
    recomputed: usize,
}

impl SummaryCache {
    /// 現在の選択の要約。版が変わっていなければ前回の結果をそのまま返す。
    pub fn get(&mut self, doc: &Document, selection: &Selection) -> &Summary {
        let key = (doc.revision(), selection.revision());
        if self.key != Some(key) {
            self.summary = summarize(doc, selection);
            self.key = Some(key);
            #[cfg(test)]
            {
                self.recomputed += 1;
            }
        }
        &self.summary
    }

    /// これまでに作り直した回数（テスト用）。
    #[cfg(test)]
    pub fn recomputed(&self) -> usize {
        self.recomputed
    }

    /// 次の `get` で必ず作り直す。図面が丸ごと入れ替わったとき（版番号が重なりうる）に呼ぶ。
    pub fn invalidate(&mut self) {
        self.key = None;
    }
}

/// 1 つ選んだ図形の表示項目のキャッシュ。頂点の多い輪は面積の計算が重いので、図面か図形が変わったときだけ
/// 作り直す。
#[derive(Debug, Default)]
pub struct ItemsCache {
    key: Option<(u64, EntityId)>,
    items: Vec<Item>,
    /// 枠だけの部品なら、その説明。
    about_frame: Option<String>,
    /// 作り直した回数。
    #[cfg(test)]
    recomputed: usize,
}

impl ItemsCache {
    /// `id` の図形 `geom` の [`items`]。
    pub fn get(&mut self, doc: &Document, id: EntityId, geom: &Geometry) -> &[Item] {
        let key = (doc.revision(), id);
        if self.key != Some(key) {
            self.items = items(geom, doc.definitions());
            let part = doc.entities().get(id);
            let part = part.filter(|e| matches!(e.geom, Geometry::Instance(_)));
            self.about_frame = part.and_then(|e| unseen::about_frame(doc, e, &doc.frame_limit()));
            self.key = Some(key);
            #[cfg(test)]
            {
                self.recomputed += 1;
            }
        }
        &self.items
    }

    /// 最後の [`Self::get`] の図形が、枠だけの部品なら、その説明。
    #[must_use]
    pub fn about_frame(&self) -> Option<&str> {
        self.about_frame.as_deref()
    }

    /// これまでに作り直した回数（テスト用）。
    #[cfg(test)]
    pub fn recomputed(&self) -> usize {
        self.recomputed
    }

    /// 次の `get` で必ず作り直す（[`SummaryCache::invalidate`]）。
    pub fn invalidate(&mut self) {
        self.key = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_core::command::{
        AddEntities, AddLayer, DefineComponent, InsertInstance, MoveEntitiesToLayer,
    };
    use cad_core::component::Placement;
    use cad_core::geom::tolerance::EPS_LEN;
    use cad_core::geom::{Arc, Circle, Line, Point2, PolyVertex, Polyline, Xline};
    use cad_core::{AciColor, Entity};

    fn add(doc: &mut Document, geom: Geometry, layer: LayerId) -> cad_core::EntityId {
        doc.apply(Box::new(AddEntities::one("TEST", Entity::new(geom, layer))))
            .expect("追加できる");
        doc.entities().ids().last().expect("追加した図形")
    }

    fn line(ax: f64, ay: f64, bx: f64, by: f64) -> Geometry {
        Geometry::Line(Line::new(Point2::new(ax, ay), Point2::new(bx, by)))
    }

    fn values(items: &[Item]) -> Vec<(&'static str, &str)> {
        items
            .iter()
            .map(|i| (i.label, i.value.as_str()))
            .collect::<Vec<_>>()
    }

    #[test]
    fn line_shows_endpoints_length_angle_and_midpoint() {
        let defs = DefinitionTable::new();
        let got = items(&line(0.0, 0.0, 30.0, 40.0), &defs);
        assert_eq!(
            values(&got),
            vec![
                ("始点 X", "0.0000"),
                ("始点 Y", "0.0000"),
                ("終点 X", "30.0000"),
                ("終点 Y", "40.0000"),
                ("長さ", "50.0000"),
                ("角度", "53.1301°"),
                ("中点 X", "15.0000"),
                ("中点 Y", "20.0000"),
            ]
        );
    }

    /// 角度は度で出て、`[0, 360)` に収まる（負の向きは 360 を足した値、真左は 180）。
    #[test]
    fn line_angle_is_in_degrees_between_0_and_360() {
        let defs = DefinitionTable::new();
        let angle = |g: Geometry| items(&g, &defs)[5].value.clone();
        assert_eq!(angle(line(0.0, 0.0, 1.0, 0.0)), "0.0000°");
        assert_eq!(angle(line(0.0, 0.0, 0.0, 1.0)), "90.0000°");
        assert_eq!(angle(line(0.0, 0.0, -1.0, 0.0)), "180.0000°");
        assert_eq!(angle(line(0.0, 0.0, 0.0, -1.0)), "270.0000°");
        assert_eq!(angle(line(0.0, 0.0, 1.0, -1.0)), "315.0000°");
    }

    /// 文の中の数値は、末尾の 0 も長い小数も出さない。0 でない値を 0 とは書かない。
    #[test]
    fn short_numbers_drop_trailing_zeros() {
        for (v, text) in [
            (10.0, "10"),
            (100.0, "100"),
            (2.5, "2.5"),
            (10.0 / 3.0, "3.3333"),
            (0.0, "0"),
            (-0.0, "0"),
            (-1.25, "-1.25"),
            (0.00002, "0.00002"),
        ] {
            assert_eq!(fmt_short(v), text);
        }
    }

    /// 計算の丸めの分だけ 0 や半回転からずれた値を、そのまま書かない。
    #[test]
    fn rounding_errors_are_not_shown() {
        use std::f64::consts::PI;

        let noise = 8.0 * f64::EPSILON;
        for v in [noise, -noise, -0.0] {
            assert_eq!(fmt_short(v), "0");
            assert_eq!(fmt_compact(v), "0");
            assert_eq!(fmt_turn(v), "0°");
            assert_eq!(fmt_turn(PI + v), "180°");
            assert_eq!(fmt_turn(v - PI), "180°");
            assert_eq!(fmt_fixed(v, 2), "0.00");
            assert_eq!(fmt_fixed(v, 0), "0");
        }
        assert_eq!(fmt_fixed(-0.004, 2), "0.00");
        assert_eq!(fmt_fixed(-0.006, 2), "-0.01");
        assert_eq!(fmt_turn(-PI / 2.0), "-90°");
        assert_eq!(fmt_turn(PI / 7.0), "25.7143°");
        // 座標 100 万の所で、長さ 1 の横向きの線が、座標の最後の 1 ビットだけずれている。
        let far = 1_000_000.0_f64;
        let off = far.next_up() - far;
        for (x, text) in [(1.0, "0°"), (-1.0, "180°")] {
            for y in [off, -off] {
                assert_eq!(fmt_turn(y.atan2(x)), text, "{x} {y}");
            }
        }
        assert_eq!(fmt_turn(PI * 1.5), "-90°");
    }

    /// 丸めると 360 や -0 になる値を、`360.0000°` や `-0.0000` で見せない。
    #[test]
    fn rounding_never_shows_360_or_negative_zero() {
        let fmt_angle = |rad: f64| fmt_deg(crate::properties_edit::display_deg(rad), fmt_num);
        // 360° のすぐ手前（丸めると 360.0000 になる）と、0 のすぐ手前の負の値。
        assert_eq!(fmt_angle(-f64::MIN_POSITIVE), "0.0000°");
        assert_eq!(fmt_angle(std::f64::consts::TAU), "0.0000°");
        assert_eq!(
            fmt_angle(std::f64::consts::TAU * (1.0 - f64::EPSILON)),
            "0.0000°"
        );
        assert_eq!(fmt_num(-f64::MIN_POSITIVE), "0.0000");
        assert_eq!(fmt_num(-0.0), "0.0000");
        assert_eq!(fmt_num(-2.5), "-2.5000");
        let trimmed = [
            (100.0, "100"),
            (-2.5, "-2.5"),
            (0.0, "0"),
            (1.0 / 3.0e9, "0"),
        ];
        for (v, text) in trimmed {
            assert_eq!(fmt_trimmed(v), text);
        }
    }

    #[test]
    fn circle_shows_center_radius_diameter_and_circumference() {
        let defs = DefinitionTable::new();
        let g = Geometry::Circle(Circle::new(Point2::new(10.0, -5.0), 2.0));
        let got = items(&g, &defs);
        assert_eq!(
            values(&got),
            vec![
                ("中心 X", "10.0000"),
                ("中心 Y", "-5.0000"),
                ("半径", "2.0000"),
                ("直径", "4.0000"),
                ("円周", "12.5664"),
                ("面積", "12.5664"),
            ]
        );
    }

    #[test]
    fn arc_shows_angles_in_degrees_sweep_and_length() {
        let defs = DefinitionTable::new();
        let g = Geometry::Arc(Arc::new(
            Point2::ORIGIN,
            10.0,
            std::f64::consts::FRAC_PI_2,
            std::f64::consts::PI,
        ));
        let got = items(&g, &defs);
        assert_eq!(
            values(&got),
            vec![
                ("中心 X", "0.0000"),
                ("中心 Y", "0.0000"),
                ("半径", "10.0000"),
                ("開始角", "90.0000°"),
                ("終了角", "180.0000°"),
                ("掃引角", "90.0000°"),
                ("弧長", "15.7080"),
            ]
        );
    }

    /// 開始角と終了角が一致する円弧は 1 周（掃引 360°）として出る。
    #[test]
    fn full_circle_arc_shows_a_360_degree_sweep() {
        let defs = DefinitionTable::new();
        let g = Geometry::Arc(Arc::new(Point2::ORIGIN, 1.0, 0.5, 0.5));
        let got = items(&g, &defs);
        assert_eq!(got[5], Item::new("掃引角", "360.0000°".to_owned()));
        // DXF の 0°→360° の円弧（終了角が 2π）も、終了角は 0°、掃引は 360°。
        let g = Geometry::Arc(Arc::new(Point2::ORIGIN, 1.0, 0.0, std::f64::consts::TAU));
        let got = items(&g, &defs);
        assert_eq!(got[4].value, "0.0000°");
        assert_eq!(got[5].value, "360.0000°");
    }

    #[test]
    fn polyline_shows_vertex_count_closed_and_length() {
        let defs = DefinitionTable::new();
        let open = Polyline::new(
            vec![Point2::ORIGIN, Point2::new(3.0, 0.0), Point2::new(3.0, 4.0)],
            false,
        );
        let got = items(&Geometry::Polyline(open.clone()), &defs);
        assert_eq!(
            values(&got),
            vec![("頂点数", "3"), ("閉じ", "いいえ"), ("長さ", "7.0000")]
        );
        let got = items(&Geometry::Polyline(open.with_closed(true)), &defs);
        assert_eq!(
            values(&got),
            vec![
                ("頂点数", "3"),
                ("閉じ", "はい"),
                ("長さ", "12.0000"),
                ("面積", "6.0000")
            ]
        );
    }

    /// 円弧の区間があれば数を出し、長さと面積は弧まで含める。面積は回る向きによらず正。
    #[test]
    fn polyline_with_arcs_shows_their_count_and_the_enclosed_area() {
        let defs = DefinitionTable::new();
        // 半径 5 の円を、時計回りの半円 2 つで描いたもの。
        let circle = Polyline::with_bulges(
            vec![
                PolyVertex::new(Point2::ORIGIN, -1.0),
                PolyVertex::new(Point2::new(10.0, 0.0), -1.0),
            ],
            true,
        );
        let got = items(&Geometry::Polyline(circle.clone()), &defs);
        assert_eq!(
            values(&got),
            vec![
                ("頂点数", "2"),
                ("円弧の区間", "2（半径 5）"),
                ("閉じ", "はい"),
                ("長さ", "31.4159"),
                ("面積", "78.5398")
            ]
        );
        assert!(got[2].editor.is_some(), "2 頂点でも開閉を変えられる");
        // 開いた線には面積を出さない。円弧の区間は 1 つ減る。
        let got = items(&Geometry::Polyline(circle.with_closed(false)), &defs);
        assert_eq!(
            values(&got),
            vec![
                ("頂点数", "2"),
                ("円弧の区間", "1（半径 5）"),
                ("閉じ", "いいえ"),
                ("長さ", "15.7080")
            ]
        );
        assert!(got[2].editor.is_some(), "開いた線を閉じ直せる");
        // 直線だけの 2 頂点は閉じられないので、切り替えも出さない。
        let two = Polyline::new(vec![Point2::ORIGIN, Point2::new(10.0, 0.0)], false);
        let got = items(&Geometry::Polyline(two), &defs);
        assert_eq!(got[1].label, "閉じ");
        assert!(got[1].editor.is_none());
    }

    /// 円弧の区間の半径。そろっていれば 1 つ、違えばいちばん小さいものと大きいもの。ほとんど平らな
    /// 円弧の途方もない半径でも、行が長くならない。
    #[test]
    fn polyline_shows_the_radius_of_its_arcs() {
        let shown = |p: Polyline| {
            let items = items(&Geometry::Polyline(p), &DefinitionTable::new());
            let arcs = items.into_iter().find(|i| i.label == "円弧の区間");
            arcs.map(|i| i.value)
        };
        let (a, b) = (Point2::new(0.3, 0.7), Point2::new(900.1, 400.9));
        for (radius, text) in [(10.0, "10"), (2.5, "2.5"), (0.1 + 0.2, "0.3")] {
            let rounded = Polyline::rounded_rectangle(a, b, radius).expect("丸められる");
            assert_eq!(shown(rounded), Some(format!("4（半径 {text}）")));
        }
        assert_eq!(
            shown(Polyline::rectangle(a, b)),
            None,
            "直線だけなら出さない"
        );

        // 幅 `chord` の弦の上の、弧の高さ `height` の円弧をつなぐ。
        let arcs = |parts: &[(f64, f64)]| {
            let mut x = 0.0;
            let mut vertices = Vec::new();
            for &(chord, height) in parts {
                vertices.push(PolyVertex::new(Point2::new(x, 0.0), 2.0 * height / chord));
                x += chord;
            }
            vertices.push(PolyVertex::from(Point2::new(x, 0.0)));
            Polyline::with_bulges(vertices, false)
        };
        let mixed = arcs(&[(40.0, 20.0), (10.0, 5.0), (20.0, -10.0)]);
        assert_eq!(shown(mixed).as_deref(), Some("3（半径 5〜20）"));
        let flat = arcs(&[(1000.0, 2.5 * EPS_LEN), (10.0, 5.0)]);
        assert_eq!(shown(flat).as_deref(), Some("2（半径 5〜5.0e13）"));
    }

    #[test]
    fn xline_shows_through_point_and_angle() {
        let defs = DefinitionTable::new();
        let g = Geometry::Xline(Xline::at_angle(
            Point2::new(1.0, 2.0),
            std::f64::consts::FRAC_PI_4,
        ));
        let got = items(&g, &defs);
        assert_eq!(
            values(&got),
            vec![
                ("通過点 X", "1.0000"),
                ("通過点 Y", "2.0000"),
                ("角度", "45.0000°")
            ]
        );
    }

    #[test]
    fn instance_shows_definition_name_and_placement() {
        let mut doc = Document::new();
        doc.apply(Box::new(DefineComponent::new(
            "COMPONENT",
            "窓",
            Point2::ORIGIN,
            vec![Entity::new(line(0.0, 0.0, 1.0, 0.0), LayerId::ZERO)],
        )))
        .expect("定義");
        let def = doc.definitions().by_name("窓").expect("あるはず");
        let placement = Placement::new(
            Point2::new(5.0, 6.0),
            -std::f64::consts::FRAC_PI_2,
            2.0,
            true,
        )
        .expect("配置");
        doc.apply(Box::new(InsertInstance::new(
            "INSERT",
            def,
            placement,
            LayerId::ZERO,
        )))
        .expect("配置");
        let id = doc.entities().ids().next().expect("インスタンス");
        let geom = &doc.entities().get(id).expect("あるはず").geom;
        let got = items(geom, doc.definitions());
        assert_eq!(
            values(&got),
            vec![
                ("定義", "窓"),
                ("基点 X", "5.0000"),
                ("基点 Y", "6.0000"),
                ("回転", "270.0000°"),
                ("倍率", "2.0000"),
                ("反転", "はい"),
            ]
        );
        // 定義が無い（壊れた図面）でも落ちない。
        let got = items(geom, &DefinitionTable::new());
        assert_eq!(got[0].value, "（定義が見つかりません）");
    }

    #[test]
    fn every_kind_has_a_distinct_label_and_items() {
        let defs = DefinitionTable::new();
        let geoms = [
            line(0.0, 0.0, 1.0, 0.0),
            Geometry::Circle(Circle::new(Point2::ORIGIN, 1.0)),
            Geometry::Arc(Arc::new(Point2::ORIGIN, 1.0, 0.0, 1.0)),
            Geometry::Polyline(Polyline::new(
                vec![Point2::ORIGIN, Point2::new(1.0, 0.0)],
                false,
            )),
            Geometry::Xline(Xline::horizontal(Point2::ORIGIN)),
        ];
        let mut labels = std::collections::BTreeSet::new();
        for g in &geoms {
            assert!(labels.insert(kind_of(g).label()));
            assert!(!items(g, &defs).is_empty());
        }
    }

    /// `Session::apply_external` はこの名前で「レイヤへの移動」を見分ける。cad-core 側の名前が
    /// 変わったら、案内が黙って出なくなる前にここで落とす。
    #[test]
    fn the_move_to_layer_command_name_matches_cad_core() {
        use cad_core::command::MoveEntitiesToLayer;
        use cad_core::Command as _;
        assert_eq!(
            MoveEntitiesToLayer::new(Vec::new(), LayerId::ZERO).name(),
            MOVE_TO_LAYER_COMMAND
        );
    }

    #[test]
    fn moved_out_note_names_the_destination_and_the_reason() {
        let mut l = Layer::new("ロック済み", AciColor::WHITE);
        l.locked = true;
        assert_eq!(
            moved_out_note(2, &l),
            "2 個を「ロック済み」へ移しました。ロック中のレイヤなので選択から外れます（U で戻せます）"
        );
        l.locked = false;
        l.visible = false;
        let hidden = moved_out_note(1, &l);
        assert!(hidden.contains("「ロック済み」へ移しました"), "{hidden}");
        assert!(
            hidden.contains("非表示") && hidden.contains("画面から消え"),
            "{hidden}"
        );
        l.locked = true;
        let both = moved_out_note(1, &l);
        assert!(
            both.contains("ロック中") && both.contains("非表示"),
            "{both}"
        );
    }

    #[test]
    fn layer_label_marks_locked_and_hidden_layers() {
        let mut l = Layer::new("壁", AciColor::WHITE);
        assert_eq!(layer_label(&l), "壁");
        l.locked = true;
        assert_eq!(layer_label(&l), "壁（ロック中）");
        l.visible = false;
        assert_eq!(layer_label(&l), "壁（ロック中・非表示）");
        l.locked = false;
        assert_eq!(layer_label(&l), "壁（非表示）");
    }

    /// 複数選択の要約: 種類ごとの件数と、共通のレイヤ（またがるなら「（複数）」）。
    #[test]
    fn summary_counts_kinds_and_finds_the_common_layer() {
        let mut doc = Document::new();
        doc.apply(Box::new(AddLayer::new("L1", AciColor::RED)))
            .expect("レイヤ");
        let l1 = doc.layers().by_name("L1").expect("L1");
        let a = add(&mut doc, line(0.0, 0.0, 1.0, 0.0), LayerId::ZERO);
        let b = add(&mut doc, line(0.0, 1.0, 1.0, 1.0), LayerId::ZERO);
        let c = add(
            &mut doc,
            Geometry::Circle(Circle::new(Point2::ORIGIN, 1.0)),
            LayerId::ZERO,
        );
        let d = add(&mut doc, line(0.0, 2.0, 1.0, 2.0), l1);

        let mut sel = Selection::new();
        assert_eq!(summarize(&doc, &sel), Summary::default());

        for id in [a, b, c] {
            sel.insert(id);
        }
        let s = summarize(&doc, &sel);
        assert_eq!(s.total, 3);
        assert_eq!(s.kinds, vec![(Kind::Line, 2), (Kind::Circle, 1)]);
        assert_eq!(s.kinds_text(), "線分 2、円 1");
        assert_eq!(s.layer, Some(CommonLayer::One(LayerId::ZERO)));

        sel.insert(d);
        let s = summarize(&doc, &sel);
        assert_eq!(s.kinds_text(), "線分 3、円 1");
        assert_eq!(s.layer, Some(CommonLayer::Mixed), "レイヤがまたがる");

        // 全部を同じレイヤへ移せば、また共通になる。
        doc.apply(Box::new(MoveEntitiesToLayer::new(sel.to_vec(), l1)))
            .expect("移動");
        assert_eq!(summarize(&doc, &sel).layer, Some(CommonLayer::One(l1)));
    }

    /// 図面に無い ID（消えた図形）は数えない。
    #[test]
    fn summary_ignores_ids_missing_from_the_document() {
        let mut doc = Document::new();
        let a = add(&mut doc, line(0.0, 0.0, 1.0, 0.0), LayerId::ZERO);
        let mut sel = Selection::new();
        sel.insert(a);
        doc.undo().expect("取り消し");
        let s = summarize(&doc, &sel);
        assert_eq!(s.total, 0);
        assert_eq!(s.layer, None);
    }

    /// 要約は図面か選択が変わったときだけ作り直す。1 万図形の全選択でもフレームごとに数え直さない。
    #[test]
    fn cache_recomputes_only_when_the_document_or_selection_changes() {
        let mut doc = Document::new();
        let a = add(&mut doc, line(0.0, 0.0, 1.0, 0.0), LayerId::ZERO);
        let b = add(&mut doc, line(0.0, 1.0, 1.0, 1.0), LayerId::ZERO);
        let mut sel = Selection::new();
        let mut cache = SummaryCache::default();

        assert_eq!(cache.get(&doc, &sel).total, 0);
        assert_eq!(cache.recomputed, 1);
        for _ in 0..100 {
            let _ = cache.get(&doc, &sel);
        }
        assert_eq!(cache.recomputed, 1, "何も変わらなければ作り直さない");

        sel.insert(a);
        assert_eq!(cache.get(&doc, &sel).total, 1);
        assert_eq!(cache.recomputed, 2, "選択が変わった");
        sel.insert(a);
        let _ = cache.get(&doc, &sel);
        assert_eq!(cache.recomputed, 2, "同じ図形をもう一度足しても変わらない");

        sel.insert(b);
        assert_eq!(cache.get(&doc, &sel).total, 2);
        assert_eq!(cache.recomputed, 3);

        doc.apply(Box::new(AddLayer::new("L1", AciColor::RED)))
            .expect("レイヤ");
        let _ = cache.get(&doc, &sel);
        assert_eq!(cache.recomputed, 4, "図面が変わった");

        cache.invalidate();
        let _ = cache.get(&doc, &sel);
        assert_eq!(cache.recomputed, 5, "無効化したら作り直す");
    }
}
