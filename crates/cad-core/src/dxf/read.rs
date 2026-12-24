//! DXF R12 の読み込み。
//!
//! # 方針
//!
//! - 知らないセクション・知らないエンティティ種別は **エラーにせず読み飛ばす**。
//!   現実の DXF ファイルには本プロトタイプが扱わない要素（`TEXT`, `DIMENSION`, …）が
//!   大量に含まれるため。読まなかった種類と件数は警告で返す（[`ReadReport`]）。
//! - `LINE` / `CIRCLE` / `ARC` / `POLYLINE`+`VERTEX`+`SEQEND` / `LWPOLYLINE` / `INSERT` は理解する。
//!   ポリラインは 2 形式ともポリラインとして読み込む（自分では `POLYLINE` 形式でしか
//!   書き出さないが、他アプリが吐いた `LWPOLYLINE` も受け付ける）。頂点のふくらみ（42）は
//!   円弧の区間になる。太さは表示しないので、あれば警告する。
//! - `BLOCKS` セクションのブロックはコンポーネント定義に、`INSERT` はインスタンスにする
//!   （Issue #109、ADR-0050）。組み立ては [`build`] を参照。用紙（レイアウト）のブロックは、中身を数えて
//!   警告するだけ。
//! - 押し出し方向（210/220/230）が `(0, 0, -1)` の図形は OCS の X が反転しているので、
//!   ワールドへ移すときに Y 軸で鏡像にする。Z 軸から傾いた押し出しは 2D に落とせないので
//!   読まずに警告する。`LINE` の座標はワールド座標（WCS）なので押し出し方向に関係しない。
//! - `LAYER` テーブルを読み、レイヤの色・表示・ロック・線種を復元する。
//!   テーブルに無いレイヤ名をエンティティが参照している場合は、その場で作る。
//! - ファイルはバイト列で受け取る（[`read_from_bytes`]）。文字コードは [`encoding`] で決め、バイナリ形式は
//!   [`binary`] でテキスト形式の並びに直すので、ここから先は 1 つの読み方だけを持つ（ADR-0070）。
//! - 並びの乱れは、形が 1 通りに決まるものだけ直して読む（`EOF` の後ろのごみ・小数点のカンマ・指数の `D`）。
//! - 途中で切れたファイルは、切れる前までを読む。区切りの行（`SECTION` や `SEQEND`）が欠けたものと、
//!   `ENTITIES` の無いものも読む。どれも図形が足りないかもしれないので、警告する。
//! - 行の組がずれているものと、数値としてパースできない値は、[`CadError::Parse`] で場所を報告する。
//!   続きを読むと、形の違う図面を黙って見せることになるため。

mod build;
mod lost;
mod xform;

use std::collections::BTreeMap;
use std::path::Path;

use super::{binary, deg_to_rad, encoding};
use crate::document::Document;
use crate::entity::Geometry;
use crate::error::{CadError, Result};
use crate::geom::tolerance::{eq_len, is_zero_len};
use crate::geom::{Arc, Circle, Line, Point2, PolyVertex, Polyline};
use crate::layer::{AciColor, ColorSpec, LineType};

pub use lost::Lost;

/// 読み込みの結果。
///
/// `warnings` には、ymcad で表せずに近似したもの・読まなかったものの説明が入る。
/// 呼び出し側はこれをユーザーへ見せること。書き出しの [`super::write::WriteReport`] と同じ約束で、
/// 黙って情報を落とさないための仕組み（ADR-0021 / ADR-0050）。
#[derive(Debug)]
pub struct ReadReport {
    /// 組み立てた図面。Undo 履歴は空で、未保存の変更も無い。
    pub document: Document,
    /// 近似・欠落の警告。
    pub warnings: Vec<String>,
    /// 元のファイルにあって `document` に無いもの。空でなければ、`document` で元のファイルを上書きすると
    /// 消えるものがある（ADR-0075）。大事な順に並ぶ（途中で切れた所と壊れている所、あとは多い順）。
    pub lost: Vec<Lost>,
    /// 読まなかった図形の、DXF の種類名（`MTEXT`）と数。元のファイルと突き合わせるときに使う。
    /// 用紙（レイアウト）の図形も入るので、`LINE` のように読める種類のこともある。
    pub unread: BTreeMap<String, usize>,
}

/// 1 組のグループコード・値。デバッグ用にソース上の行番号（1 始まり、値行の行番号）も持つ。
#[derive(Debug, Clone, Copy)]
struct Pair<'a> {
    code: i32,
    value: &'a str,
    /// エラーメッセージ用の、値行の行番号（1 始まり）。
    line: usize,
}

/// テキストの行の並び。
#[derive(Clone)]
struct Lines<'a> {
    /// まだ取り出していない所。
    rest: &'a str,
    /// 行の区切り。
    end: u8,
    /// 取り出した行の数。
    count: usize,
}

impl<'a> Lines<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            rest: text,
            end: encoding::line_end(text.as_bytes()),
            count: 0,
        }
    }

    /// 1 行を、前後の空白を除いて取り出す（`\r\n` の `\r` もここで落ちる）。
    fn line(&mut self) -> Option<&'a str> {
        if self.rest.is_empty() {
            return None;
        }
        // 行は数文字なので、`split_once` より 1 バイトずつ見るほうが速い。
        let end = self.rest.bytes().position(|b| b == self.end);
        let line = &self.rest[..end.unwrap_or(self.rest.len())];
        self.rest = end.map_or("", |end| &self.rest[end + 1..]);
        self.count += 1;
        Some(line.trim_ascii())
    }

    /// グループコードの行・値の行の組を取り出す。注釈（999）は、どこにあっても飛ばす。
    fn pair(&mut self) -> Result<Option<Pair<'a>>> {
        while let Some(code) = self.line() {
            let Ok(code) = code.parse() else {
                let why = if self.count == 1 {
                    "DXF のファイルではないようです"
                } else {
                    "ここより前で行が抜けているか、余分な行があります"
                };
                return Err(CadError::Parse {
                    line: self.count,
                    message: format!(
                        "グループコード（数字）の行のはずが{}です。{why}",
                        quote(code)
                    ),
                });
            };
            let Some(value) = self.line() else {
                break;
            };
            if code != 999 {
                let line = self.count;
                return Ok(Some(Pair { code, value, line }));
            }
        }
        Ok(None)
    }

    /// 次の組が、セクションの名前（2）か。
    ///
    /// 図形にも `SECTION`（切断面）という種類があるので、`0 SECTION` だけではセクションの始まりと言えない。
    fn names_section(&self) -> bool {
        matches!(self.clone().pair(), Ok(Some(Pair { code: 2, .. })))
    }
}

/// 始まりと終わりで対になる、区切りの行。
const ENDS: [(&str, &str); 3] = [
    ("SECTION", "ENDSEC"),
    ("TABLE", "ENDTAB"),
    ("BLOCK", "ENDBLK"),
];

/// 組を先頭から順に読むカーソル。次の 1 組を先に見ておく。
///
/// `0 EOF` で終わりとし、その後ろ（Ctrl-Z・空行・ごみ）は見ない。
struct Reader<'a> {
    lines: Lines<'a>,
    /// 次の組。`None` なら終わり。
    next: Option<Pair<'a>>,
    /// `next` が `POLYLINE` か、それに続く `VERTEX` のレコードにあるか。
    in_polyline: bool,
    /// [`ENDS`] のそれぞれで、始まりだけが出てきていて、終わりがまだか。
    open: [bool; ENDS.len()],
    /// いちばん新しいレコードの見出し。
    record: &'a str,
    /// 欠けているか名前の壊れた、区切りの行の数。
    broken: usize,
}

impl<'a> Reader<'a> {
    fn new(text: &'a str) -> Result<Self> {
        let mut reader = Self {
            lines: Lines::new(text),
            next: None,
            in_polyline: false,
            open: [false; ENDS.len()],
            record: "",
            broken: 0,
        };
        reader.advance()?;
        Ok(reader)
    }

    /// `next` を 1 つ進める。
    ///
    /// `SEQEND` の無いポリラインには、次の図形の手前に `SEQEND` を補う（無いと、後ろの図形を全部
    /// 頂点の続きとして読み飛ばしてしまう）。
    fn advance(&mut self) -> Result<()> {
        let before = self.lines.clone();
        self.next = self.lines.pair()?;
        if self.next.is_some_and(|p| p.code != 0) {
            return Ok(());
        }
        let mut record = self.next.map_or("EOF", |p| p.value);
        if self.in_polyline && !matches!(record, "VERTEX" | "SEQEND") {
            record = "SEQEND";
            self.broken += 1;
            self.next = Some(Pair {
                code: 0,
                value: record,
                line: before.count,
            });
            self.lines = before;
        } else if record == "EOF" {
            self.next = None;
            self.lines.rest = "";
        }
        self.in_polyline = record == "POLYLINE" || (self.in_polyline && record == "VERTEX");
        for (open, (begin, end)) in self.open.iter_mut().zip(ENDS) {
            if record == end {
                // 同じ終わりの行が続くだけなら、余分なだけで、抜けた中身は無い。
                self.broken += usize::from(!*open && self.record != end);
                *open = false;
            } else if record == begin && (begin != "SECTION" || self.lines.names_section()) {
                self.broken += usize::from(*open);
                *open = true;
            }
        }
        self.record = record;
        Ok(())
    }

    /// 次の組を読んで消費する。終わりなら `None`。
    fn next_pair(&mut self) -> Result<Option<Pair<'a>>> {
        let pair = self.next;
        self.advance()?;
        Ok(pair)
    }

    /// 次の組を要求する。無ければファイルが途中で切れているとみなしエラーにする。
    fn require_pair(&mut self) -> Result<Pair<'a>> {
        self.next_pair()?.ok_or_else(|| CadError::Parse {
            line: self.lines.count,
            message: "ファイルが途中で終わっています".to_string(),
        })
    }

    /// 次の「グループコード 0」の手前まで（= 1 レコード分の属性）を読み進める。
    fn read_attrs(&mut self) -> Result<Vec<Pair<'a>>> {
        let mut out = Vec::new();
        while let Some(p) = self.next.filter(|p| p.code != 0) {
            out.push(p);
            self.advance()?;
        }
        Ok(out)
    }

    /// いまのセクションの、次のレコードの見出し（グループコード 0 の組）を読む。
    ///
    /// 終わりなら、そこを消費せずに `None`。`ENDSEC` が無いまま次のセクションが始まるものと、
    /// ファイルが終わるものも、セクションの終わりとみなす。
    fn next_record(&mut self) -> Result<Option<Pair<'a>>> {
        while let Some(p) = self.next {
            let ends = match (p.code, p.value) {
                (0, "ENDSEC") => true,
                (0, "SECTION") => self.lines.names_section(),
                _ => false,
            };
            if ends {
                break;
            }
            self.advance()?;
            if p.code == 0 {
                return Ok(Some(p));
            }
        }
        Ok(None)
    }
}

/// エラーに載せる、行の中身。長い行は途中まで。
fn quote(line: &str) -> String {
    match line.char_indices().nth(40) {
        _ if line.is_empty() => "空の行".to_owned(),
        Some((end, _)) => format!("「{}…」", line[..end].escape_debug()),
        None => format!("「{}」", line.escape_debug()),
    }
}

/// 途中で切れたファイルなら、最後まで書かれている所までの長さを返す。
///
/// 切れた所のレコードは値が足りず、読むと違う形になるので含めない。頂点の途中ならポリラインごと外す。
/// 行の組がずれているものは切れたとは言えないので `None`（読むときに、場所を言ってエラーになる）。
fn cut_short(text: &str) -> Option<usize> {
    let text = text.trim_end_matches(|c: char| c.is_ascii_whitespace() || "\0\x1a".contains(c));
    // ほとんどのファイルは `0 EOF` で終わっているので、全体を見ずに済ませる。
    let mut tail = text.rsplit(['\n', '\r']).map(str::trim_ascii);
    if tail.next() == Some("EOF") && tail.find(|line| !line.is_empty()) == Some("0") {
        return None;
    }
    let mut lines = Lines::new(text);
    let (mut at, mut complete) = (0, 0);
    while let Some(p) = lines.pair().ok()? {
        let end = text.len() - lines.rest.len();
        // いちばん最後の見出しは、名前の途中かもしれない（`VERT`）。
        let is_last = lines.rest.is_empty();
        match p.value {
            _ if p.code != 0 => {}
            "EOF" => return None,
            "SEQEND" => complete = end,
            "VERTEX" => {}
            name if is_last && ["VERTEX", "SEQEND"].iter().any(|v| v.starts_with(name)) => {}
            _ => complete = at,
        }
        at = end;
    }
    Some(complete)
}

/// 実数を読む。指数を `D` で書くもの（`1.0D+02`）と、小数点がカンマのもの（`0,5`）も受ける。
fn parse_f64_pair(p: Pair<'_>) -> Result<f64> {
    let relaxed = || {
        let value = p.value.replace(['D', 'd'], "E").replace(',', ".");
        // 桁の 1 つが `D` に化けたもの（`58.1D964`）を、無限大にしない。
        value.parse().ok().filter(|v: &f64| v.is_finite())
    };
    p.value
        .parse()
        .ok()
        .or_else(relaxed)
        .ok_or_else(|| CadError::Parse {
            line: p.line,
            message: format!(
                "グループコード {} の値を数値として読めません: {}",
                p.code,
                quote(p.value)
            ),
        })
}

fn parse_i32_pair(p: Pair<'_>) -> Result<i32> {
    p.value.parse::<i32>().map_err(|_| CadError::Parse {
        line: p.line,
        message: format!(
            "グループコード {} の値を整数として読めません: {}",
            p.code,
            quote(p.value)
        ),
    })
}

fn linetype_from_dxf_name(name: &str) -> LineType {
    match name.trim().to_ascii_uppercase().as_str() {
        "DASHED" => LineType::Dashed,
        "CENTER" => LineType::Center,
        "HIDDEN" => LineType::Hidden,
        _ => LineType::Continuous,
    }
}

/// `LAYER` テーブルの 1 レコードぶんの中間表現。
struct LayerRecord {
    name: String,
    color: AciColor,
    visible: bool,
    locked: bool,
    linetype: LineType,
}

// ---- TABLES セクション ------------------------------------------------------

fn build_layer_record(attrs: &[Pair<'_>]) -> Result<Option<LayerRecord>> {
    let mut name = None;
    let mut color = AciColor::WHITE;
    let mut visible = true;
    let mut locked = false;
    let mut linetype = LineType::Continuous;

    for &p in attrs {
        match p.code {
            2 => name = Some(encoding::unescape(p.value)),
            62 => {
                let raw = parse_i32_pair(p)?;
                visible = raw >= 0;
                color = AciColor(u8::try_from(raw.unsigned_abs()).unwrap_or(AciColor::WHITE.0));
            }
            70 => {
                let flags = parse_i32_pair(p)?;
                locked = flags & 4 != 0;
            }
            6 => linetype = linetype_from_dxf_name(p.value),
            _ => {}
        }
    }

    Ok(name.map(|name| LayerRecord {
        name,
        color,
        visible,
        locked,
        linetype,
    }))
}

/// `TABLES` セクションから、レイヤ（`LAYER` テーブルのレコード）を読む。
fn parse_tables(reader: &mut Reader<'_>, out: &mut Vec<LayerRecord>) -> Result<()> {
    while let Some(p) = reader.next_record()? {
        if p.value == "LAYER" {
            out.extend(build_layer_record(&reader.read_attrs()?)?);
        }
    }
    Ok(())
}

// ---- 色・押し出し方向 -------------------------------------------------------

/// エンティティの色（62）を読む。
///
/// - `256` は BYLAYER（`ColorSpec::ByLayer`）
/// - `0` は BYBLOCK。`ColorSpec` に BYBLOCK が無いので BYLAYER に寄せ、件数を数えて警告する
///   （変種を足すのはエンティティモデルの変更になる。ADR-0050）
/// - `1..=255` は ACI。負の値（エンティティでは本来使わない）は絶対値を取る
/// - それ以外（`257` = BYOBJECT など）は BYLAYER
fn color_from_pair(p: Pair<'_>, tally: &mut Tally) -> Result<ColorSpec> {
    let raw = parse_i32_pair(p)?.unsigned_abs();
    Ok(match raw {
        0 => {
            tally.byblock += 1;
            ColorSpec::ByLayer
        }
        1..=255 => ColorSpec::Aci(AciColor(u8::try_from(raw).unwrap_or(u8::MAX))),
        _ => ColorSpec::ByLayer,
    })
}

/// 押し出し方向（210/220/230）から決まる、OCS → ワールドの扱い。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ocs {
    /// `(0, 0, 1)`。OCS がそのままワールド。
    Identity,
    /// `(0, 0, -1)`。arbitrary axis algorithm で OCS の X 軸が `(-1, 0, 0)`、
    /// Y 軸が `(0, 1, 0)` になるので、ワールドでは Y 軸に関する鏡像。
    MirrorX,
    /// Z 軸から傾いている。2D に落とせない。
    Oblique,
}

impl Ocs {
    fn from_extrusion(e: [f64; 3]) -> Self {
        let len = (e[0] * e[0] + e[1] * e[1] + e[2] * e[2]).sqrt();
        if !len.is_finite() || is_zero_len(len) {
            // 零ベクトルは不正。既定の向きとして扱う。
            return Self::Identity;
        }
        if is_zero_len(e[0] / len) && is_zero_len(e[1] / len) {
            if e[2] > 0.0 {
                Self::Identity
            } else {
                Self::MirrorX
            }
        } else {
            Self::Oblique
        }
    }
}

/// 押し出し方向 Z<0 のときにかける鏡像の軸（原点を通る垂直線）。
const Y_AXIS: Line = Line {
    a: Point2 { x: 0.0, y: 0.0 },
    b: Point2 { x: 0.0, y: 1.0 },
};

/// OCS の図形をワールドへ移す。傾いた押し出しなら数えて `None`。
///
/// 鏡像に `Geometry::mirrored` を使うのは、円弧の開始角・終了角の入れ替え
/// （ADR-0020）を再実装しないため。
fn ocs_to_world(geom: Geometry, ocs: Ocs, tally: &mut Tally) -> Option<Geometry> {
    match ocs {
        Ocs::Identity => Some(geom),
        Ocs::MirrorX => Some(geom.mirrored(&Y_AXIS)),
        Ocs::Oblique => {
            tally.oblique += 1;
            None
        }
    }
}

// ---- 中間表現 ---------------------------------------------------------------

/// 読んだ図形 1 つ。レイヤは名前のまま持ち、`Document` の組み立てで解決する。
struct RawEntity {
    kind: RawKind,
    layer: String,
    color: ColorSpec,
}

/// 図形の中身。`INSERT` は参照先のブロックが揃ってから解決するので別に持つ。
enum RawKind {
    /// 線分・円・円弧・ポリライン（ワールド座標、またはブロック座標）。
    Geom(Geometry),
    /// ブロック参照。
    Insert(InsertRecord),
}

/// `INSERT` 1 件ぶんの中間表現。
struct InsertRecord {
    /// 参照するブロック名（2）。
    block: String,
    /// 挿入点（10/20、OCS）。
    insert: Point2,
    /// X / Y 倍率（41/42、既定 1）。43（Z）は 2D なので使わない。
    sx: f64,
    sy: f64,
    /// 回転角 [rad]（50 は度）。
    rotation: f64,
    /// 押し出し方向が Z<0。
    mirror_ocs: bool,
    /// MINSERT の列数（70）・行数（71）。0 以下は 1 とみなす。
    cols: u32,
    rows: u32,
    /// MINSERT の列の間隔（44）・行の間隔（45）。
    col_spacing: f64,
    row_spacing: f64,
}

/// `BLOCK` … `ENDBLK` 1 つぶんの中間表現。
struct BlockRecord {
    /// ブロック名（2）。
    name: String,
    /// フラグ（70）。1 = 匿名、4 = 外部参照、8 = 外部参照のオーバーレイ。
    flags: i32,
    /// 基点（10/20）。
    base: Point2,
    /// 中身。
    entities: Vec<RawEntity>,
    /// 中身を読むときに数えたもの。定義にしたブロックのぶんだけ警告に足す。
    tally: Tally,
}

/// 読むときに数えるもの。ブロックごとと `ENTITIES` ごとに持ち、使ったぶんだけ警告に足す
/// （寸法の匿名ブロック `*D…` のように定義にしないブロックの中身まで数えないため）。
#[derive(Default)]
struct Tally {
    /// 読まなかった種類と件数。
    unread: BTreeMap<String, usize>,
    /// ビューポートの件数（用紙そのものの枠も含む）。
    viewports: usize,
    /// BYBLOCK を BYLAYER に寄せた件数。
    byblock: usize,
    /// 押し出し方向が傾いていて読まなかった件数。
    oblique: usize,
    /// 太さを持つポリラインの本数（線として読み、太さは落とす）。
    wide: usize,
    /// ふくらみの値が NaN・無限大だった頂点の個数（直線でつなぐ）。
    broken_bulges: usize,
}

impl Tally {
    fn skip(&mut self, kind: &str) {
        *self.unread.entry(kind.to_owned()).or_default() += 1;
    }

    /// 次のビューポートが、用紙そのものの枠か。
    ///
    /// CAD が用紙ごとに 1 つ持たせるもので、利用者が置いたものではない。番号（69）は 1。まだ開いたことの
    /// ない用紙ではどのビューポートも 0 以下で、最初の 1 つが枠。枠の無いファイルで置いたものを見落とさない
    /// ように、用紙をそのままの大きさで映す（高さ 41 と、映す範囲の高さ 45 が同じ）ことも確かめる。
    fn next_viewport_is_sheet(&mut self, attrs: &[Pair<'_>]) -> bool {
        self.viewports += 1;
        let find = |code| attrs.iter().find(|p| p.code == code).copied();
        let number = find(69).and_then(|p| p.value.parse().ok()).unwrap_or(0);
        let height = |code| find(code).and_then(|p| parse_f64_pair(p).ok());
        let is_full_size =
            matches!((height(41), height(45)), (Some(paper), Some(view)) if eq_len(paper, view));
        number == 1 || (number < 1 && self.viewports == 1 && is_full_size)
    }

    fn absorb(&mut self, other: &Self) {
        for (k, n) in &other.unread {
            *self.unread.entry(k.clone()).or_default() += n;
        }
        self.byblock += other.byblock;
        self.oblique += other.oblique;
        self.wide += other.wide;
        self.broken_bulges += other.broken_bulges;
    }
}

// ---- エンティティ（ENTITIES と BLOCKS で共通） --------------------------------

/// 図形に共通する属性（レイヤ・色・押し出し方向）。
struct CommonAttrs {
    layer: String,
    color: ColorSpec,
    extrusion: [f64; 3],
}

impl CommonAttrs {
    fn new() -> Self {
        Self {
            layer: "0".to_string(),
            color: ColorSpec::ByLayer,
            extrusion: [0.0, 0.0, 1.0],
        }
    }

    /// 共通の属性なら取り込んで `true`。
    fn take(&mut self, p: Pair<'_>, tally: &mut Tally) -> Result<bool> {
        match p.code {
            8 => self.layer = encoding::unescape(p.value),
            62 => self.color = color_from_pair(p, tally)?,
            210 => self.extrusion[0] = parse_f64_pair(p)?,
            220 => self.extrusion[1] = parse_f64_pair(p)?,
            230 => self.extrusion[2] = parse_f64_pair(p)?,
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn ocs(&self) -> Ocs {
        Ocs::from_extrusion(self.extrusion)
    }

    fn into_raw(self, kind: RawKind) -> RawEntity {
        RawEntity {
            kind,
            layer: self.layer,
            color: self.color,
        }
    }

    fn into_geom(self, geom: Geometry) -> RawEntity {
        self.into_raw(RawKind::Geom(geom))
    }
}

/// `LINE`。座標はワールド座標（WCS）なので、押し出し方向は形に関係しない。
fn parse_line(reader: &mut Reader<'_>, tally: &mut Tally) -> Result<Option<RawEntity>> {
    let mut common = CommonAttrs::new();
    let (mut ax, mut ay, mut bx, mut by) = (0.0, 0.0, 0.0, 0.0);
    for p in reader.read_attrs()? {
        if common.take(p, tally)? {
            continue;
        }
        match p.code {
            10 => ax = parse_f64_pair(p)?,
            20 => ay = parse_f64_pair(p)?,
            11 => bx = parse_f64_pair(p)?,
            21 => by = parse_f64_pair(p)?,
            _ => {}
        }
    }
    let geom = Geometry::Line(Line::new(Point2::new(ax, ay), Point2::new(bx, by)));
    Ok(Some(common.into_geom(geom)))
}

fn parse_circle(reader: &mut Reader<'_>, tally: &mut Tally) -> Result<Option<RawEntity>> {
    let mut common = CommonAttrs::new();
    let (mut cx, mut cy, mut radius) = (0.0, 0.0, 0.0);
    for p in reader.read_attrs()? {
        if common.take(p, tally)? {
            continue;
        }
        match p.code {
            10 => cx = parse_f64_pair(p)?,
            20 => cy = parse_f64_pair(p)?,
            40 => radius = parse_f64_pair(p)?,
            _ => {}
        }
    }
    let geom = Geometry::Circle(Circle::new(Point2::new(cx, cy), radius));
    let ocs = common.ocs();
    Ok(ocs_to_world(geom, ocs, tally).map(|g| common.into_geom(g)))
}

fn parse_arc(reader: &mut Reader<'_>, tally: &mut Tally) -> Result<Option<RawEntity>> {
    let mut common = CommonAttrs::new();
    let (mut cx, mut cy, mut radius, mut start_deg, mut end_deg) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for p in reader.read_attrs()? {
        if common.take(p, tally)? {
            continue;
        }
        match p.code {
            10 => cx = parse_f64_pair(p)?,
            20 => cy = parse_f64_pair(p)?,
            40 => radius = parse_f64_pair(p)?,
            // 角度の変換は deg_to_rad の 1 箇所だけを通す。
            50 => start_deg = parse_f64_pair(p)?,
            51 => end_deg = parse_f64_pair(p)?,
            _ => {}
        }
    }
    let geom = Geometry::Arc(Arc::new(
        Point2::new(cx, cy),
        radius,
        deg_to_rad(start_deg),
        deg_to_rad(end_deg),
    ));
    let ocs = common.ocs();
    Ok(ocs_to_world(geom, ocs, tally).map(|g| common.into_geom(g)))
}

/// `POLYLINE` のフラグ（70）のうち、頂点がワールド座標になるもの
/// （8 = 3D ポリライン、16 = 3D メッシュ、64 = ポリフェースメッシュ）。
/// それ以外（2D ポリライン）の頂点は OCS。
const POLYLINE_WCS_FLAGS: i32 = 8 | 16 | 64;

/// `VERTEX` のフラグ（70）のうち、スプラインあてはめの**制御点**を表すビット。
const VERTEX_CONTROL_POINT: i32 = 16;

/// 頂点のふくらみ（42）を読む。
///
/// `NaN` や無限大は数値として読めてしまうが、形が決まらない。直線（0）として読み、
/// 件数を数えて警告する。そのまま持つと、`.ymc` に保存したファイルが開けなくなる。
fn parse_bulge(p: Pair<'_>, tally: &mut Tally) -> Result<f64> {
    let bulge = parse_f64_pair(p)?;
    if bulge.is_finite() {
        return Ok(bulge);
    }
    tally.broken_bulges += 1;
    Ok(0.0)
}

/// `POLYLINE` + `VERTEX`* + `SEQEND`（R12 の伝統的な形式）を読む。
///
/// スプラインをあてはめたポリラインは、曲線の上の頂点の前に制御点の頂点も並んでいる。
/// 制御点は図に現れない（AutoCAD も既定では表示しない）ので外す。残りが無いときだけ
/// 制御点を結ぶ。曲線（円弧）をあてはめたポリラインの頂点は、足された頂点も元の頂点も
/// 曲線の上にあり、あいだの形はふくらみが表すので、そのまま全部使う。
fn parse_polyline(reader: &mut Reader<'_>, tally: &mut Tally) -> Result<Option<RawEntity>> {
    let mut common = CommonAttrs::new();
    let mut flags = 0;
    let mut wide = false;
    for p in reader.read_attrs()? {
        if common.take(p, tally)? {
            continue;
        }
        match p.code {
            70 => flags = parse_i32_pair(p)?,
            // 頂点に太さが無いときの既定の太さ（始点側・終点側）。
            40 | 41 => wide |= parse_f64_pair(p)? > 0.0,
            _ => {}
        }
    }

    let mut vertices = Vec::new();
    let mut control_points = Vec::new();
    loop {
        let p = reader.require_pair()?;
        if p.code != 0 {
            // read_attrs() が既に 0 の手前まで読んでいるので通常は通らないが、念のため。
            continue;
        }
        match p.value {
            "VERTEX" => {
                let (mut vx, mut vy, mut bulge, mut vertex_flags) = (0.0, 0.0, 0.0, 0);
                for vp in reader.read_attrs()? {
                    match vp.code {
                        10 => vx = parse_f64_pair(vp)?,
                        20 => vy = parse_f64_pair(vp)?,
                        40 | 41 => wide |= parse_f64_pair(vp)? > 0.0,
                        42 => bulge = parse_bulge(vp, tally)?,
                        70 => vertex_flags = parse_i32_pair(vp)?,
                        _ => {}
                    }
                }
                let vertex = PolyVertex::new(Point2::new(vx, vy), bulge);
                if vertex_flags & VERTEX_CONTROL_POINT != 0 {
                    control_points.push(vertex);
                } else {
                    vertices.push(vertex);
                }
            }
            "SEQEND" => {
                let _ = reader.read_attrs()?;
                break;
            }
            _ => {
                // 未知の内容が紛れ込んでいても諦めずに読み飛ばす。
                let _ = reader.read_attrs()?;
            }
        }
    }

    if vertices.is_empty() {
        vertices = control_points;
    }
    let ocs = if flags & POLYLINE_WCS_FLAGS != 0 {
        // 3D のポリラインとメッシュに円弧の区間は無い（ふくらみは平面の上でしか決まらない）。
        for v in &mut vertices {
            v.bulge = 0.0;
        }
        Ocs::Identity
    } else {
        common.ocs()
    };
    let geom = Geometry::Polyline(Polyline::with_bulges(vertices, flags & 1 != 0));
    let geom = ocs_to_world(geom, ocs, tally);
    tally.wide += usize::from(wide && geom.is_some());
    Ok(geom.map(|g| common.into_geom(g)))
}

/// `LWPOLYLINE`（R12 には無いが、新しいアプリが吐いたファイル用に読めるようにする）を読む。
///
/// 頂点は `VERTEX` サブエンティティではなく、10/20 の組が並ぶだけの単純な属性列として
/// 埋め込まれている。DXF の慣習どおり 10 の直後に対応する 20 が来る前提で読む。
/// 頂点ごとの値（太さ 40/41・ふくらみ 42）は、その頂点の 20 の後ろに続く。
fn parse_lwpolyline(reader: &mut Reader<'_>, tally: &mut Tally) -> Result<Option<RawEntity>> {
    let mut common = CommonAttrs::new();
    let mut closed = false;
    let mut wide = false;
    let mut vertices: Vec<PolyVertex> = Vec::new();
    let mut pending_x: Option<f64> = None;

    for p in reader.read_attrs()? {
        if common.take(p, tally)? {
            continue;
        }
        match p.code {
            70 => closed = parse_i32_pair(p)? & 1 != 0,
            10 => pending_x = Some(parse_f64_pair(p)?),
            20 => {
                let y = parse_f64_pair(p)?;
                let x = pending_x.take().unwrap_or(0.0);
                vertices.push(PolyVertex::from(Point2::new(x, y)));
            }
            42 => {
                let bulge = parse_bulge(p, tally)?;
                if let Some(last) = vertices.last_mut() {
                    *last = PolyVertex::new(last.point, bulge);
                }
            }
            // 頂点ごとの太さ（始点側・終点側）と、全体で一定の太さ。
            40 | 41 | 43 => wide |= parse_f64_pair(p)? > 0.0,
            _ => {}
        }
    }

    let geom = Geometry::Polyline(Polyline::with_bulges(vertices, closed));
    let geom = ocs_to_world(geom, common.ocs(), tally);
    tally.wide += usize::from(wide && geom.is_some());
    Ok(geom.map(|g| common.into_geom(g)))
}

/// `INSERT`（と MINSERT）を読む。
///
/// 66 = 1 なら後ろに `ATTRIB` … `SEQEND` が続くので、ここでまとめて読み飛ばす
/// （属性の中身は文字なので非スコープ。件数は「読まなかった種類」に数える）。
fn parse_insert(reader: &mut Reader<'_>, tally: &mut Tally) -> Result<Option<RawEntity>> {
    let mut common = CommonAttrs::new();
    let mut block = String::new();
    let (mut ix, mut iy) = (0.0, 0.0);
    let (mut sx, mut sy, mut rot_deg) = (1.0, 1.0, 0.0);
    let (mut cols, mut rows) = (1, 1);
    let (mut col_spacing, mut row_spacing) = (0.0, 0.0);
    let mut attribs_follow = false;
    for p in reader.read_attrs()? {
        if common.take(p, tally)? {
            continue;
        }
        match p.code {
            2 => block = encoding::unescape(p.value),
            10 => ix = parse_f64_pair(p)?,
            20 => iy = parse_f64_pair(p)?,
            41 => sx = parse_f64_pair(p)?,
            42 => sy = parse_f64_pair(p)?,
            50 => rot_deg = parse_f64_pair(p)?,
            70 => cols = parse_i32_pair(p)?,
            71 => rows = parse_i32_pair(p)?,
            44 => col_spacing = parse_f64_pair(p)?,
            45 => row_spacing = parse_f64_pair(p)?,
            66 => attribs_follow = parse_i32_pair(p)? == 1,
            _ => {}
        }
    }

    if attribs_follow {
        skip_attribs(reader, tally)?;
    }

    let mirror_ocs = match common.ocs() {
        Ocs::Identity => false,
        Ocs::MirrorX => true,
        Ocs::Oblique => {
            tally.oblique += 1;
            return Ok(None);
        }
    };
    let count = |n: i32| u32::try_from(n).unwrap_or(0).max(1);
    let record = InsertRecord {
        block,
        insert: Point2::new(ix, iy),
        sx,
        sy,
        rotation: deg_to_rad(rot_deg),
        mirror_ocs,
        cols: count(cols),
        rows: count(rows),
        col_spacing,
        row_spacing,
    };
    Ok(Some(common.into_raw(RawKind::Insert(record))))
}

/// `INSERT` の後ろの `ATTRIB`* `SEQEND` を読み飛ばす。
///
/// `SEQEND` が無いまま次の図形が来た壊れたファイルでは、そこで止める（次の図形を食べない）。
fn skip_attribs(reader: &mut Reader<'_>, tally: &mut Tally) -> Result<()> {
    while let Some(p) = reader
        .next
        .filter(|p| matches!(p.value, "ATTRIB" | "SEQEND"))
    {
        reader.advance()?;
        reader.read_attrs()?;
        if p.value == "SEQEND" {
            break;
        }
        tally.skip("ATTRIB");
    }
    Ok(())
}

/// 図形 1 つを読む（直前に `0` / `kind` のペアを読んだところから）。
///
/// `ENTITIES` とブロックの中身で**同じ関数**を使う。読めない種類は数えて読み飛ばす。
fn parse_entity(
    reader: &mut Reader<'_>,
    kind: &str,
    tally: &mut Tally,
) -> Result<Option<RawEntity>> {
    match kind {
        "LINE" => parse_line(reader, tally),
        "CIRCLE" => parse_circle(reader, tally),
        "ARC" => parse_arc(reader, tally),
        "POLYLINE" => parse_polyline(reader, tally),
        "LWPOLYLINE" => parse_lwpolyline(reader, tally),
        "INSERT" => parse_insert(reader, tally),
        _ => skip_entity(reader, kind, tally).map(|()| None),
    }
}

/// 図形 1 つを、種類だけ数えて読み飛ばす。
fn skip_entity(reader: &mut Reader<'_>, kind: &str, tally: &mut Tally) -> Result<()> {
    // ポリラインの頂点は、ポリラインで数えてある。
    let is_part = kind == "SEQEND" || (kind == "VERTEX" && reader.in_polyline);
    let attrs = reader.read_attrs()?;
    if !is_part && !(kind == "VIEWPORT" && tally.next_viewport_is_sheet(&attrs)) {
        tally.skip(kind);
    }
    Ok(())
}

fn parse_entities(
    reader: &mut Reader<'_>,
    out: &mut Vec<RawEntity>,
    tally: &mut Tally,
) -> Result<()> {
    while let Some(p) = reader.next_record()? {
        out.extend(parse_entity(reader, p.value, tally)?);
    }
    Ok(())
}

// ---- BLOCKS セクション --------------------------------------------------------

/// `BLOCKS` セクションを読む。
fn parse_blocks(reader: &mut Reader<'_>, out: &mut Vec<BlockRecord>) -> Result<()> {
    while let Some(p) = reader.next_record()? {
        if p.value == "BLOCK" {
            out.push(parse_block(reader)?);
        }
    }
    Ok(())
}

/// `BLOCK` の見出しから `ENDBLK` までを読む。`ENDBLK` が無ければ、次の `BLOCK` かセクションの終わりまで。
fn parse_block(reader: &mut Reader<'_>) -> Result<BlockRecord> {
    let mut name = None;
    let mut alt_name = None;
    let mut flags = 0;
    let (mut bx, mut by) = (0.0, 0.0);
    for p in reader.read_attrs()? {
        match p.code {
            2 => name = Some(encoding::unescape(p.value)),
            3 => alt_name = Some(encoding::unescape(p.value)),
            70 => flags = parse_i32_pair(p)?,
            10 => bx = parse_f64_pair(p)?,
            20 => by = parse_f64_pair(p)?,
            _ => {}
        }
    }
    let mut block = BlockRecord {
        name: name.or(alt_name).unwrap_or_default(),
        flags,
        base: Point2::new(bx, by),
        entities: Vec::new(),
        tally: Tally::default(),
    };

    // 用紙の図形は図面に入れないので、数えるだけ。
    let is_layout = build::is_layout_block(&block.name);
    while reader.next.is_some_and(|p| p.value != "BLOCK") {
        let Some(p) = reader.next_record()?.filter(|p| p.value != "ENDBLK") else {
            break;
        };
        if is_layout {
            skip_entity(reader, p.value, &mut block.tally)?;
        } else {
            let entity = parse_entity(reader, p.value, &mut block.tally)?;
            block.entities.extend(entity);
        }
    }
    Ok(block)
}

// ---- 公開 API ---------------------------------------------------------------

/// DXF のファイルの中身を読み、新しい [`Document`] を組み立てて返す。
///
/// テキスト形式とバイナリ形式のどちらでもよい。文字コードもここで決めるので、ファイルを開く側で
/// 文字列に直さないこと（ADR-0070）。組の 2 つ目は、読んだ文字コードの人に見せる名前。
///
/// # Errors
///
/// [`read_from_str`] と同じ。空のファイルも [`CadError::Parse`]。中身が DWG なら [`CadError::Dwg`]。
/// バイナリ形式で、DXF に無いグループコードが出てきたら [`CadError::Format`]。
pub fn read_from_bytes(bytes: &[u8]) -> Result<(ReadReport, &'static str)> {
    if super::is_dwg(bytes) {
        return Err(CadError::Dwg);
    }
    if bytes.trim_ascii().is_empty() {
        return Err(CadError::Parse {
            line: 1,
            message: "ファイルが空です".to_owned(),
        });
    }
    let from_binary = binary::to_text(bytes)?;
    let decoded = encoding::decode(from_binary.as_deref().unwrap_or(bytes));
    let mut report = read_from_str(&decoded.text).map_err(|e| match e {
        // バイナリ形式に行は無い。ここまで来て起きるのは途中切れだけなので、ファイルの終わりを指す。
        CadError::Parse { message, .. } if from_binary.is_some() => CadError::Format {
            offset: bytes.len(),
            message,
        },
        e => e,
    })?;
    report.warnings.splice(..0, decoded.warnings);
    Ok((report, decoded.encoding))
}

/// DXF テキストを読み、新しい [`Document`] を組み立てて返す。
///
/// # Errors
///
/// 行の組がずれている・数値として読めない値がある等、構文として成立しない入力と、途中で切れていて
/// 図形が 1 つも残らない入力の場合 [`CadError::Parse`]。
pub fn read_from_str(text: &str) -> Result<ReadReport> {
    read_with_limits(text, build::Limits::DEFAULT)
}

/// [`read_from_str`] の本体。上限をテストから差し込めるように分けてある。
fn read_with_limits(text: &str, limits: build::Limits) -> Result<ReadReport> {
    let cut = cut_short(text);
    let mut reader = Reader::new(&text[..cut.unwrap_or(text.len())])?;
    let mut layer_records = Vec::new();
    let mut entity_records = Vec::new();
    let mut entity_tally = Tally::default();
    let mut block_records = Vec::new();
    let mut has_entities = false;

    while let Some(p) = reader.next_pair()? {
        if (p.code, p.value) != (0, "SECTION") {
            continue;
        }
        match reader.next.map(|name| name.value) {
            Some("TABLES") => parse_tables(&mut reader, &mut layer_records)?,
            Some("BLOCKS") => parse_blocks(&mut reader, &mut block_records)?,
            Some("ENTITIES") => {
                has_entities = true;
                parse_entities(&mut reader, &mut entity_records, &mut entity_tally)?;
            }
            Some("HEADER" | "CLASSES" | "OBJECTS" | "THUMBNAILIMAGE" | "ACDSDATA") => {}
            // 名前が壊れている。中身は読めない。
            _ => reader.broken += 1,
        }
    }

    let count = entity_records.len();
    if cut.is_some() && count == 0 && entity_tally.unread.is_empty() && entity_tally.oblique == 0 {
        return Err(CadError::Parse {
            line: text.lines().count().max(1),
            message: "ファイルが途中で終わっていて（終わりの印の EOF がありません）、図形を 1 つも\
                      読めませんでした"
                .to_owned(),
        });
    }
    let mut report = build::build_document(
        layer_records,
        entity_records,
        entity_tally,
        block_records,
        limits,
    )?;
    if cut.is_some() {
        let warning = format!(
            "ファイルが途中で終わっています（終わりの印の EOF がありません）。書きかけの図形は捨て、\
             その前までの図形 {} 個を読み込みました。元のファイルをもらい直してください",
            report.document.entities().len()
        );
        report.warnings.insert(0, warning);
        report.lost.insert(0, Lost::new("書きかけの図形", 1));
        return Ok(report);
    }
    let broken = reader.broken + reader.open.iter().filter(|open| **open).count();
    let mut holes = String::new();
    if broken > 0 {
        holes += &format!("区切りの行（ENDSEC など）が {broken} か所で欠けています。");
    }
    if !has_entities {
        holes += "図形のセクション（ENTITIES）がありません。";
    }
    if !holes.is_empty() {
        holes += "ファイルが壊れていて、図形が足りないかもしれません";
        report.warnings.insert(0, holes);
        let count = broken.max(1);
        report.lost.insert(0, Lost::new("壊れている所", count));
    }
    Ok(report)
}

/// DXF ファイルを読み、新しい [`Document`] を組み立てて返す。
///
/// # Errors
///
/// ファイルが読めない場合 [`CadError::Io`]。中身は [`read_from_bytes`] と同じ。
pub fn read_from_file(path: &Path) -> Result<ReadReport> {
    let bytes = std::fs::read(path).map_err(|e| CadError::cannot_read(&e))?;
    let (mut report, _) = read_from_bytes(&bytes)?;
    report.document.mark_saved(Some(path.to_path_buf()));
    Ok(report)
}
