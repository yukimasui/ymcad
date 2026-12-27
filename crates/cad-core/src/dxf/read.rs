//! DXF R12 の読み込み。
//!
//! # 方針
//!
//! - 知らないセクション・知らないエンティティ種別は **エラーにせず読み飛ばす**。
//!   現実の DXF ファイルには本プロトタイプが扱わない要素（`IMAGE`, `MLINE`, …）が
//!   大量に含まれるため。読まなかった種類と件数は警告で返す（[`ReadReport`]）。
//! - `LINE` / `CIRCLE` / `ARC` / `POLYLINE`+`VERTEX`+`SEQEND` / `LWPOLYLINE` / `INSERT` は理解する。
//!   ポリラインは 2 形式ともポリラインとして読み込む（自分では `POLYLINE` 形式でしか
//!   書き出さないが、他アプリが吐いた `LWPOLYLINE` も受け付ける）。頂点のふくらみ（42）は
//!   円弧の区間になる。太さは表示しないので、あれば警告する。同じ `POLYLINE` で書かれるメッシュは、
//!   上から見た辺の線にする（[`mesh`]）。
//! - 同じ種類の無い図形も、線として出せるものは今ある図形にする（ADR-0078）。`SPLINE` / `ELLIPSE` は円弧を
//!   つないだポリライン（[`curve`]）、表・引き出し線は線と文字のグループ、`HATCH`・`SOLID`・
//!   `TRACE` は塗り（[`hatch`]。塗れないものは輪郭）、
//!   `3DFACE` は辺の線（[`shapes`]・[`leader`]）。そうしたことは警告で返す。
//! - 寸法は、測る点から作った寸法が、ファイルの中の絵と同じに見えれば寸法の図形にする。ほかは線と文字の
//!   グループ（[`dimension`]、ADR-0085）。
//! - `TEXT` / `MTEXT` / `ATTRIB` / `ATTDEF` は文字の図形にする（[`text`]・[`mtext`]、ADR-0080）。ブロック参照の
//!   属性は、参照と 1 つのグループにする。
//! - `OBJECTS` セクションからは、図形のまとまり（`GROUP`）とブロック参照の切り抜きを数えるだけ（[`objects`]）。
//! - `BLOCKS` セクションのブロックはコンポーネント定義に、`INSERT` はインスタンスにする
//!   （Issue #109、ADR-0050）。組み立ては [`build`] を参照。
//! - 図面に入れるのは、モデル空間の見えている図形だけ。用紙（レイアウト）の図形と、非表示（60）の図形は、
//!   数えて警告する。モデル空間に見える形が無いファイルだけは、用紙の図形を図面に入れる。
//! - 押し出し方向（210/220/230）が `(0, 0, -1)` の図形は OCS の X が反転しているので、
//!   ワールドへ移すときに Y 軸で鏡像にする。Z 軸から傾いた押し出しは 2D に落とせないので
//!   読まずに警告する。`LINE` の座標はワールド座標（WCS）なので押し出し方向に関係しない。
//! - `LAYER` テーブルを読み、レイヤの色・表示・ロック・線種を復元する。凍結は非表示にする。
//!   1677 万色（420）と、ymcad に無い線種は、近いものにする（[`looks`]・[`linetype`]）。
//!   テーブルに無いレイヤ名をエンティティが参照している場合は、その場で作る。
//! - ファイルはバイト列で受け取る（[`read_from_bytes`]）。文字コードは [`encoding`] で決め、バイナリ形式は
//!   [`binary`] でテキスト形式の並びに直すので、ここから先は 1 つの読み方だけを持つ（ADR-0070）。
//! - 並びの乱れは、形が 1 通りに決まるものだけ直して読む（`EOF` の後ろのごみ・小数点のカンマ・指数の `D`）。
//! - 座標や大きさが NaN・無限大・けた違いに大きい図形は、その図形だけ読まずに警告する（[`range`]）。
//! - 途中で切れたファイルは、切れる前までを読む。区切りの行（`SECTION` や `SEQEND`）が欠けたものと、
//!   `ENTITIES` の無いものも読む。どれも図形が足りないかもしれないので、警告する。
//! - 行の組がずれているものと、数値としてパースできない値は、[`CadError::Parse`] で場所を報告する。
//!   続きを読むと、形の違う図面を黙って見せることになるため。

mod build;
mod curve;
mod dim_style;
mod dimension;
mod hatch;
mod leader;
mod linetype;
mod looks;
mod lost;
mod mesh;
mod mtext;
mod objects;
mod range;
mod shapes;
mod text;
mod xform;

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use dim_style::DimStyles;
use linetype::Linetypes;
use looks::OwnLooks;
use lost::Kinds;
use objects::{Handle, Objects};
use text::{Outcome, Styles};

use super::write::is_split;
use super::{binary, deg_to_rad, encoding};
use crate::document::Document;
use crate::entity::Geometry;
use crate::error::{CadError, Result};
use crate::geom::tolerance::{eq_len, is_zero_len};
use crate::geom::{Arc, Circle, Line, Point2, PolyVertex, Polyline};
use crate::layer::{AciColor, ColorSpec};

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
    /// 消えるものがある（ADR-0075）。大事な順に並ぶ。途中で切れた所と壊れている所、図形や部品、
    /// 見た目だけのものの順で、同じ中では多い順。
    pub lost: Vec<Lost>,
    /// 読まなかった図形の、DXF の種類名（`MTEXT`）と数。元のファイルと突き合わせるときに使う。
    /// 用紙（レイアウト）の図形・非表示の図形・値の壊れた図形も入るので、`LINE` のように読める種類の
    /// こともある。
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

    /// ファイルの先頭にある注釈（999）。書いたソフトの名前を入れるものがある。無ければ空。
    fn first_comment(mut self) -> &'a str {
        let is_comment = self.line() == Some("999");
        self.line().filter(|_| is_comment).unwrap_or_default()
    }

    /// 1 行を、前後の空白を除いて取り出す（`\r\n` の `\r` もここで落ちる）。
    fn line(&mut self) -> Option<&'a str> {
        self.untrimmed().map(str::trim_ascii)
    }

    /// 1 行を、空白を残して取り出す。
    fn untrimmed(&mut self) -> Option<&'a str> {
        if self.rest.is_empty() {
            return None;
        }
        // 行は数文字なので、`split_once` より 1 バイトずつ見るほうが速い。
        let end = self.rest.bytes().position(|b| b == self.end);
        let line = &self.rest[..end.unwrap_or(self.rest.len())];
        self.rest = end.map_or("", |end| &self.rest[end + 1..]);
        self.count += 1;
        Some(line.trim_end_matches('\r'))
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
            // 文字の中身（1・3・304）は、前後の空白にも意味がある。長い文字は、単語の間でも分けて書く。
            let is_content = matches!(code, 1 | 3 | 304);
            let Some(value) = (if is_content {
                self.untrimmed()
            } else {
                self.line()
            }) else {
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
    /// もう探した 1677 万色（420）→ [`looks::true_color`] の結果。
    true_colors: HashMap<&'a str, Option<(AciColor, bool)>>,
    /// レイヤの名前（ファイルに書いてあるまま）→ 番号。
    layers: HashMap<&'a str, usize>,
    /// ブロックの名前（大文字にそろえたもの）→ 番号。
    blocks: HashMap<String, usize>,
    curves: curve::Budget,
    dim_styles: DimStyles,
    text_styles: Styles,
}

impl<'a> Reader<'a> {
    fn new(text: &'a str, limits: &build::Limits) -> Result<Self> {
        let mut reader = Self {
            lines: Lines::new(text),
            next: None,
            in_polyline: false,
            open: [false; ENDS.len()],
            record: "",
            broken: 0,
            true_colors: HashMap::new(),
            layers: HashMap::new(),
            blocks: HashMap::new(),
            curves: curve::Budget::new(limits.fine_vertices, limits.max_vertices),
            dim_styles: DimStyles::default(),
            text_styles: Styles::new(Lines::new(text).first_comment()),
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

    /// 次の「グループコード 0」の手前まで（= 1 レコード分の属性）を読み、`out` の中身を入れ替える。
    fn read_attrs(&mut self, out: &mut Vec<Pair<'a>>) -> Result<()> {
        out.clear();
        while let Some(p) = self.next.filter(|p| p.code != 0) {
            out.push(p);
            self.advance()?;
        }
        Ok(())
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

    /// 次のレコードが `kind` なら、`record` に読んで `true`。図形に続く部品（頂点・属性）を集めるのに使う。
    fn read_if(&mut self, kind: &str, record: &mut Record<'a>) -> Result<bool> {
        let Some(head) = self.next.filter(|p| (p.code, p.value) == (0, kind)) else {
            return Ok(false);
        };
        self.advance()?;
        record.read(self, head.value)?;
        Ok(true)
    }

    /// 図形の 1677 万色（420）にいちばん近い番号の色。
    ///
    /// 1 色探すのに 1 µs ほどかかり、毎回探すと、全部の図形に色を書いた図面を開く時間が倍になる。
    /// 使う色の数は図形の数よりずっと少ないので、探した色を覚えておく。
    fn true_color(&mut self, value: &'a str) -> Option<(AciColor, bool)> {
        let known = self.true_colors.entry(value);
        *known.or_insert_with(|| looks::true_color(value))
    }

    /// レイヤの名前の番号。出てきた順に 0 から。
    ///
    /// 図形にもブロックの参照にも、名前でなく番号を持たせる。名前のままだと、並べたブロックの図形を増やすたびに
    /// 引き直すことになり、5 万文字の名前がある 50 KB の DXF で 15 秒かかった。
    fn layer_number(&mut self, name: &'a str) -> usize {
        let next = self.layers.len();
        *self.layers.entry(name).or_insert(next)
    }

    /// ブロックの名前の番号。DXF のブロック名は大文字・小文字を区別しない。
    fn block_number(&mut self, name: &str) -> usize {
        let next = self.blocks.len();
        *self.blocks.entry(name.to_uppercase()).or_insert(next)
    }

    /// 番号の順に並べた、レイヤの名前。
    fn layer_names(&self) -> Vec<String> {
        let mut names = vec![String::new(); self.layers.len()];
        for (name, number) in &self.layers {
            names[*number] = encoding::unescape(name);
        }
        names
    }
}

/// 図形 1 つぶんの、見出しと属性。入れ物は、次の図形でも使い回す（毎回確保すると、開く時間が 1 割ほど延びる）。
#[derive(Default)]
struct Record<'a> {
    /// DXF の種類名。
    kind: &'a str,
    attrs: Vec<Pair<'a>>,
    /// 前の図形の続きか（ポリラインの頂点と、続きの終わりの印）。
    is_part: bool,
}

impl<'a> Record<'a> {
    /// 見出しを読んだところから、次の見出しの手前まで読む。
    fn read(&mut self, reader: &mut Reader<'a>, kind: &'a str) -> Result<()> {
        self.kind = kind;
        self.is_part = kind == "SEQEND" || (kind == "VERTEX" && reader.in_polyline);
        reader.read_attrs(&mut self.attrs)
    }

    /// グループコードが `code` の、最初の組。
    fn find(&self, code: i32) -> Option<Pair<'a>> {
        self.attrs.iter().find(|p| p.code == code).copied()
    }

    /// `code` の整数。無いときと、読めないときは 0（読まない種類の図形も見るので、エラーにはしない）。
    fn number(&self, code: i32) -> i32 {
        let value = self.find(code).and_then(|p| p.value.parse().ok());
        value.unwrap_or(0)
    }

    /// `code` の値が 1 か。
    fn is_set(&self, code: i32) -> bool {
        self.number(code) == 1
    }

    /// 旗の集まり（70）。無ければ 0。
    fn flags(&self) -> Result<i32> {
        self.find(70).map_or(Ok(0), parse_i32_pair)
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
        let value = p.value.to_ascii_lowercase();
        // Windows の CAD は、NaN を `-nan(ind)`、古いものは NaN と無限大を `1.#QNAN`・`1.#INF` と書く。
        if value.contains("nan") || value.contains("1.#") {
            return Some(f64::NAN);
        }
        let value = value.replace('d', "e").replace(',', ".");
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

/// `LAYER` テーブルの 1 レコードぶんの中間表現。
struct LayerRecord {
    name: String,
    color: AciColor,
    /// 色の指定（420）を、近い番号の色にした。
    is_recolored: bool,
    visible: bool,
    /// 凍結（70 の 1）。`visible` にも入っている。
    frozen: bool,
    locked: bool,
    /// 線種の名前（6）。`LTYPE` テーブルが後ろにあってもよいように、組み立てるときに線種へ直す。
    linetype: String,
    /// 線の太さ（370）。負の値は、決まった太さが無いという印。
    lineweight: i32,
}

// ---- HEADER セクション ------------------------------------------------------

/// `HEADER` セクションから、使う設定を読む。名前（9）の後ろに、値の組が続く。
fn parse_header(reader: &mut Reader<'_>, out: &mut Parsed) -> Result<()> {
    let mut attrs = Vec::new();
    reader.read_attrs(&mut attrs)?;
    for pair in attrs.windows(2) {
        if let [Pair { code: 9, value, .. }, setting] = pair {
            if *value == "$CLAYER" {
                out.current_layer = Some(encoding::unescape(setting.value));
            }
            reader.dim_styles.take_header(value, *setting);
            reader.text_styles.take_header(value, *setting);
        }
    }
    Ok(())
}

// ---- TABLES セクション ------------------------------------------------------

fn build_layer_record(attrs: &[Pair<'_>]) -> Result<Option<LayerRecord>> {
    let mut name = None;
    let mut color = AciColor::WHITE;
    let mut true_color = None;
    let mut visible = true;
    let mut frozen = false;
    let mut locked = false;
    let mut linetype = String::new();
    let mut lineweight = -1;

    for &p in attrs {
        match p.code {
            2 => name = Some(encoding::unescape(p.value)),
            62 => {
                let raw = parse_i32_pair(p)?;
                visible = raw >= 0;
                color = AciColor(u8::try_from(raw.unsigned_abs()).unwrap_or(AciColor::WHITE.0));
            }
            420 => true_color = looks::true_color(p.value),
            70 => {
                let flags = parse_i32_pair(p)?;
                frozen = flags & 1 != 0;
                locked = flags & 4 != 0;
            }
            6 => linetype = p.value.to_owned(),
            370 => lineweight = p.value.parse().unwrap_or(lineweight),
            _ => {}
        }
    }

    // 1677 万色があるとき、番号の色は、古い CAD のための近い色。
    let (color, is_recolored) = true_color.unwrap_or((color, false));
    Ok(name.map(|name| LayerRecord {
        name,
        color,
        is_recolored,
        // ymcad に凍結は無い。見えないことは同じ。
        visible: visible && !frozen,
        frozen,
        locked,
        linetype,
        lineweight,
    }))
}

/// `TABLES` セクションから、レイヤと線種を読む。
fn parse_tables(reader: &mut Reader<'_>, out: &mut Parsed) -> Result<()> {
    let mut record = Record::default();
    while let Some(p) = reader.next_record()? {
        record.read(reader, p.value)?;
        match record.kind {
            "LAYER" => out.layers.extend(build_layer_record(&record.attrs)?),
            "LTYPE" => out.linetypes.add(&record.attrs),
            "DIMSTYLE" => reader.dim_styles.add(&record),
            "BLOCK_RECORD" => reader.dim_styles.add_block(&record),
            "STYLE" => reader.text_styles.add(&record),
            _ => {}
        }
    }
    Ok(())
}

// ---- 色・押し出し方向 -------------------------------------------------------

/// エンティティの色（62）を読む。
///
/// - `256` は BYLAYER（`ColorSpec::ByLayer`）
/// - `0` は BYBLOCK。`ColorSpec` に BYBLOCK が無いので BYLAYER に寄せ、件数を数えて警告する
///   （変種を足すのはエンティティモデルの変更になる。ADR-0050）。ブロックの中のレイヤ 0 の図形と、
///   ブロック参照の属性は、置いた側の色になるので数えない（ADR-0077・0080）
/// - `1..=255` は ACI。負の値（エンティティでは本来使わない）は絶対値を取る
/// - それ以外（`257` = BYOBJECT など）は BYLAYER
fn color_from_pair(p: Pair<'_>, looks: &mut OwnLooks) -> Result<ColorSpec> {
    let raw = parse_i32_pair(p)?.unsigned_abs();
    looks.is_byblock = raw == 0;
    Ok(match u8::try_from(raw) {
        Ok(aci @ 1..) => ColorSpec::Aci(AciColor(aci)),
        _ => ColorSpec::ByLayer,
    })
}

/// 図形が非表示なら 1 になるグループコード。
const HIDDEN: i32 = 60;

/// 図形が用紙（レイアウト）にあれば 1 になるグループコード。
const ON_PAPER: i32 = 67;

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

// ---- 中間表現 ---------------------------------------------------------------

/// ファイルから読み取ったもの。ここから [`build`] が図面を組み立てる。
#[derive(Default)]
struct Parsed {
    layers: Vec<LayerRecord>,
    /// ヘッダに書いてある、現在レイヤの名前（`$CLAYER`）。
    current_layer: Option<String>,
    /// 図形のレイヤの名前（[`RawEntity::layer`] の順）。
    layer_names: Vec<String>,
    linetypes: Linetypes,
    blocks: Vec<BlockRecord>,
    /// `ENTITIES` の、モデル空間の図形。
    model: Contents,
    /// `ENTITIES` の、用紙（レイアウト）の図形。
    paper: Contents,
    objects: Objects,
}

/// モデル空間・用紙・ブロックの、どれか 1 つの中身。
#[derive(Default)]
struct Contents {
    entities: Vec<RawEntity>,
    tally: Tally,
}

impl Contents {
    /// ファイルにあった図形。読んだものも、読まなかったものも数える。
    fn kinds(&self) -> Kinds {
        let mut kinds = self.tally.left_out();
        for entity in &self.entities {
            kinds.add(entity.kind);
        }
        kinds
    }
}

/// 読んだ図形 1 つ。
struct RawEntity {
    /// DXF の種類名。
    kind: &'static str,
    handle: Handle,
    shape: RawShape,
    /// レイヤの名前の番号（[`Parsed::layer_names`]）。`Document` の組み立てで解決する。
    layer: usize,
    color: ColorSpec,
    looks: OwnLooks,
    /// この後ろに並ぶ図形のうち、これと 1 つにまとめる数（ブロック参照の、見える属性）。
    followers: usize,
}

/// 図形の中身。`INSERT` は参照先のブロックが揃ってから解決するので別に持つ。
enum RawShape {
    /// 線分・円・円弧・ポリライン・文字（ワールド座標、またはブロック座標）。
    Geom(Geometry),
    /// 1 つの図形を直した、何本かの線と文字（1 つ以上）。
    Lines(Vec<Geometry>),
    /// ブロック参照。
    Insert(InsertRecord),
    /// 絵をブロックに描いてある図形（寸法・表）。置いた所の図形として、ばらの線と文字で出す。
    Picture(InsertRecord, Option<Box<dimension::Proposal>>),
}

impl RawShape {
    /// ブロックへの参照なら、その中身。
    ///
    /// 参照をたどる所は、ここを通す。`Insert` だけを見ると、自分を指す寸法のような循環を見落とす。
    fn reference(&self) -> Option<&InsertRecord> {
        match self {
            Self::Insert(rec) | Self::Picture(rec, _) => Some(rec),
            Self::Geom(_) | Self::Lines(_) => None,
        }
    }

    /// 押し出し方向が Z<0 の図形を、ワールドへ移す。
    ///
    /// 鏡像に `Geometry::mirrored` を使うのは、円弧の開始角・終了角の入れ替え
    /// （ADR-0020）を再実装しないため。
    fn mirrored(self) -> Self {
        match self {
            Self::Geom(geom) => Self::Geom(geom.mirrored(&Y_AXIS)),
            Self::Lines(lines) => {
                Self::Lines(lines.iter().map(|geom| geom.mirrored(&Y_AXIS)).collect())
            }
            Self::Insert(rec) => Self::Insert(rec.mirrored()),
            Self::Picture(rec, _) => Self::Picture(rec.mirrored(), None),
        }
    }
}

/// `INSERT` 1 件ぶんの中間表現。
struct InsertRecord {
    /// 参照するブロック名（2）と、その番号（[`Reader::block_number`]）。
    block: String,
    key: usize,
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

impl InsertRecord {
    /// `block`（番号は `key`）を、`insert` に `rotation` 回して、そのままの大きさで 1 つ置く。
    fn at(block: String, key: usize, insert: Point2, rotation: f64) -> Self {
        Self {
            block,
            key,
            insert,
            sx: 1.0,
            sy: 1.0,
            rotation,
            mirror_ocs: false,
            cols: 1,
            rows: 1,
            col_spacing: 0.0,
            row_spacing: 0.0,
        }
    }

    fn mirrored(self) -> Self {
        Self {
            mirror_ocs: true,
            ..self
        }
    }
}

/// `BLOCK` … `ENDBLK` 1 つぶんの中間表現。
struct BlockRecord {
    /// ブロック名（2）と、その番号（[`Reader::block_number`]）。
    name: String,
    key: usize,
    /// フラグ（70）。1 = 匿名、4 = 外部参照、8 = 外部参照のオーバーレイ。
    flags: i32,
    /// 基点（10/20）。
    base: Point2,
    /// 中身。数えたものは、定義にしたブロックのぶんだけ警告に足す。
    contents: Contents,
}

/// 読むときに数えるもの。[`Contents`] ごとに持ち、図面に使ったぶんだけ警告に足す
/// （寸法の匿名ブロック `*D…` のように定義にしないブロックの中身まで数えないため）。
#[derive(Default)]
struct Tally {
    /// 読めない種類の図形。
    unread: Kinds,
    /// 非表示の図形。
    hidden: Kinds,
    /// 押し出し方向が傾いている図形。
    oblique: Kinds,
    /// 座標や大きさの値が壊れている図形。
    broken: Kinds,
    /// ビューポートの件数（用紙そのものの枠も含む）。
    viewports: usize,
    /// 線に直したメッシュの件数。
    meshes: usize,
    /// ymcad に同じ種類が無く、今ある図形の線にした図形。
    simplified: Kinds,
    /// 文字のまま読めたが、書くと行ごとに分かれる文字の件数。
    multiline: usize,
    /// `simplified` のうち、曲線が多いので、粗く近似したものの件数。
    coarse: usize,
    /// 塗れないので、輪郭の線にしたハッチングの件数。
    outlined_hatches: usize,
    /// 1 色の塗りにしたグラデーションの件数。
    gradients: usize,
    /// 曲線が多すぎるので読まなかった図形。
    too_many: Kinds,
    /// ふくらみの値が NaN・無限大だった頂点の個数（直線でつなぐ）。
    broken_bulges: usize,
    /// 属性のひな形（`ATTDEF`）の件数。元の CAD でも、置いた所には出ない。
    templates: usize,
}

impl Tally {
    /// 図形として数えるものか。前の図形の続きと、用紙そのものの枠は数えない。
    fn is_entity(&mut self, record: &Record<'_>) -> bool {
        !(record.is_part || record.kind == "VIEWPORT" && self.next_viewport_is_sheet(record))
    }

    /// 次のビューポートが、用紙そのものの枠か。
    ///
    /// CAD が用紙ごとに 1 つ持たせるもので、利用者が置いたものではない。番号（69）は 1。まだ開いたことの
    /// ない用紙ではどのビューポートも 0 以下で、最初の 1 つが枠。枠の無いファイルで置いたものを見落とさない
    /// ように、用紙をそのままの大きさで映す（高さ 41 と、映す範囲の高さ 45 が同じ）ことも確かめる。
    fn next_viewport_is_sheet(&mut self, viewport: &Record<'_>) -> bool {
        self.viewports += 1;
        let number = viewport.number(69);
        let height = |code| viewport.find(code).and_then(|p| parse_f64_pair(p).ok());
        let is_full_size =
            matches!((height(41), height(45)), (Some(paper), Some(view)) if eq_len(paper, view));
        number == 1 || (number < 1 && self.viewports == 1 && is_full_size)
    }

    /// 読まなかった図形。
    fn left_out(&self) -> Kinds {
        let mut kinds = Kinds::default();
        let reasons = [&self.unread, &self.hidden, &self.oblique];
        for part in reasons.into_iter().chain([&self.broken, &self.too_many]) {
            kinds.absorb(part);
        }
        kinds
    }

    fn absorb(&mut self, other: &Self) {
        self.unread.absorb(&other.unread);
        self.hidden.absorb(&other.hidden);
        self.oblique.absorb(&other.oblique);
        self.broken.absorb(&other.broken);
        self.meshes += other.meshes;
        self.simplified.absorb(&other.simplified);
        self.multiline += other.multiline;
        self.coarse += other.coarse;
        self.outlined_hatches += other.outlined_hatches;
        self.gradients += other.gradients;
        self.too_many.absorb(&other.too_many);
        self.broken_bulges += other.broken_bulges;
        self.templates += other.templates;
    }
}

// ---- エンティティ（ENTITIES と BLOCKS で共通） --------------------------------

/// 図形に共通する属性。
struct CommonAttrs {
    layer: usize,
    color: ColorSpec,
    ocs: Ocs,
    looks: OwnLooks,
    /// 押し出し方向の値が読めない。`shapes::KINDS` と `text::KINDS` の図形だけ。
    is_broken: bool,
}

impl CommonAttrs {
    /// 読めない値は、エラーにする（ADR-0070 の決定 4）。ただし、前は読み飛ばしていた種類（`shapes::KINDS` と `text::KINDS`）では、
    /// 値 1 つのために、開けていたファイルを開けなくしない。色は書いていないものとし、押し出し方向は、その図形だけを
    /// 値の壊れた図形にする。
    fn read<'a>(reader: &mut Reader<'a>, record: &Record<'a>) -> Result<Self> {
        let is_lenient = shapes::KINDS.contains(&record.kind) || text::KINDS.contains(&record.kind);
        let mut layer = "0";
        let mut color = ColorSpec::ByLayer;
        let mut true_color = None;
        let mut looks = OwnLooks::default();
        let mut extrusion = [0.0, 0.0, 1.0];
        for &p in shapes::common_attrs(record) {
            match p.code {
                8 => layer = p.value,
                62 => match color_from_pair(p, &mut looks) {
                    Err(_) if is_lenient => {}
                    read => color = read?,
                },
                420 => true_color = reader.true_color(p.value),
                210 | 220 | 230 => {
                    let i = usize::from(p.code >= 220) + usize::from(p.code == 230);
                    extrusion[i] = if is_lenient {
                        curve::number(p)
                    } else {
                        parse_f64_pair(p)?
                    };
                }
                _ => looks.take(p),
            }
        }
        if let Some((nearest, is_recolored)) = true_color {
            color = ColorSpec::Aci(nearest);
            looks.is_recolored = is_recolored;
            looks.is_byblock = false;
        }
        Ok(Self {
            layer: reader.layer_number(layer),
            color,
            ocs: Ocs::from_extrusion(extrusion),
            looks,
            is_broken: is_lenient && !extrusion.iter().all(|e| e.is_finite()),
        })
    }
}

/// `LINE`。座標はワールド座標（WCS）なので、押し出し方向は形に関係しない。
fn parse_line(record: &Record<'_>, common: &mut CommonAttrs) -> Result<Geometry> {
    common.ocs = Ocs::Identity;
    let (mut ax, mut ay, mut bx, mut by) = (0.0, 0.0, 0.0, 0.0);
    for &p in &record.attrs {
        match p.code {
            10 => ax = parse_f64_pair(p)?,
            20 => ay = parse_f64_pair(p)?,
            11 => bx = parse_f64_pair(p)?,
            21 => by = parse_f64_pair(p)?,
            _ => {}
        }
    }
    let line = Line::new(Point2::new(ax, ay), Point2::new(bx, by));
    Ok(Geometry::Line(line))
}

fn parse_circle(record: &Record<'_>) -> Result<Geometry> {
    let (mut cx, mut cy, mut radius) = (0.0, 0.0, 0.0);
    for &p in &record.attrs {
        match p.code {
            10 => cx = parse_f64_pair(p)?,
            20 => cy = parse_f64_pair(p)?,
            40 => radius = parse_f64_pair(p)?,
            _ => {}
        }
    }
    Ok(Geometry::Circle(Circle::new(Point2::new(cx, cy), radius)))
}

fn parse_arc(record: &Record<'_>) -> Result<Geometry> {
    let (mut cx, mut cy, mut radius, mut start_deg, mut end_deg) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for &p in &record.attrs {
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
    Ok(Geometry::Arc(Arc::new(
        Point2::new(cx, cy),
        radius,
        deg_to_rad(start_deg),
        deg_to_rad(end_deg),
    )))
}

/// `POLYLINE` のフラグ（70）の、格子状のメッシュ。
const GRID_MESH: i32 = 16;

/// `POLYLINE` のフラグ（70）の、面を 1 つずつ書くメッシュ（ポリフェースメッシュ）。
const POLYFACE_MESH: i32 = 64;

/// `POLYLINE` のフラグ（70）のうち、頂点がワールド座標になるもの（8 = 3D ポリライン）。
/// それ以外（2D ポリライン）の頂点は OCS。
const POLYLINE_WCS_FLAGS: i32 = 8 | GRID_MESH | POLYFACE_MESH;

/// `VERTEX` のフラグ（70）のうち、スプラインあてはめの**制御点**を表すビット。
const VERTEX_CONTROL_POINT: i32 = 16;

/// `VERTEX` のフラグ（70）のうち、メッシュの頂点（64）と、ポリフェースメッシュの一部（128）。
/// 128 だけなら、頂点でなく面で、頂点の番号（71〜74）を持つ。
const VERTEX_MESH: i32 = 64 | VERTEX_FACE;
const VERTEX_FACE: i32 = 128;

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
///
/// メッシュ（格子・ポリフェース）も同じ形式で書かれる。
fn parse_polyline(
    reader: &mut Reader<'_>,
    record: &Record<'_>,
    common: &mut CommonAttrs,
    tally: &mut Tally,
) -> Result<RawShape> {
    let flags = record.flags()?;
    for &p in &record.attrs {
        // 頂点に太さが無いときの既定の太さ（始点側・終点側）。
        if matches!(p.code, 40 | 41) {
            common.looks.width = common.looks.width.max(parse_f64_pair(p)?);
        }
    }

    let mut vertices = Vec::new();
    let mut control_points = Vec::new();
    let mut faces = Vec::new();
    let mut vertex = Record::default();
    while reader.read_if("VERTEX", &mut vertex)? {
        let (mut x, mut y, mut bulge, mut vertex_flags) = (0.0, 0.0, 0.0, 0);
        for &p in &vertex.attrs {
            match p.code {
                10 => x = parse_f64_pair(p)?,
                20 => y = parse_f64_pair(p)?,
                40 | 41 => common.looks.width = common.looks.width.max(parse_f64_pair(p)?),
                42 => bulge = parse_bulge(p, tally)?,
                70 => vertex_flags = parse_i32_pair(p)?,
                _ => {}
            }
        }
        let point = PolyVertex::new(Point2::new(x, y), bulge);
        if flags & POLYFACE_MESH != 0 && vertex_flags & VERTEX_MESH == VERTEX_FACE {
            faces.push([71, 72, 73, 74].map(|code| vertex.number(code)));
        } else if vertex_flags & VERTEX_CONTROL_POINT != 0 {
            control_points.push(point);
        } else {
            vertices.push(point);
        }
    }

    // 曲面をあてはめた格子では、制御点の数が 71・72、曲面の上の頂点の数が 73・74 になる。
    let is_fitted = !control_points.is_empty() && !vertices.is_empty();
    if vertices.is_empty() {
        vertices = control_points;
    }
    if flags & POLYLINE_WCS_FLAGS != 0 {
        common.ocs = Ocs::Identity;
        // 3D のポリラインとメッシュに円弧の区間は無い（ふくらみは平面の上でしか決まらない）。
        for v in &mut vertices {
            v.bulge = 0.0;
        }
    }
    let polyline = Polyline::with_bulges(vertices, flags & 1 != 0);
    if flags & (POLYFACE_MESH | GRID_MESH) == 0 {
        return Ok(RawShape::Geom(Geometry::Polyline(polyline)));
    }
    let points: Vec<Point2> = polyline.points().collect();
    Ok(RawShape::Lines(if flags & POLYFACE_MESH != 0 {
        mesh::faces(&points, &faces)
    } else {
        let [rows, columns] = if is_fitted { [73, 74] } else { [71, 72] };
        let grid = mesh::Grid {
            rows: record.number(rows),
            columns: record.number(columns),
            rows_close: flags & 1 != 0,
            columns_close: flags & 32 != 0,
        };
        mesh::grid(&points, grid)
    }))
}

/// `LWPOLYLINE`（R12 には無いが、新しいアプリが吐いたファイル用に読めるようにする）を読む。
///
/// 頂点は `VERTEX` サブエンティティではなく、10/20 の組が並ぶだけの単純な属性列として
/// 埋め込まれている。DXF の慣習どおり 10 の直後に対応する 20 が来る前提で読む。
/// 頂点ごとの値（太さ 40/41・ふくらみ 42）は、その頂点の 20 の後ろに続く。
fn parse_lwpolyline(
    record: &Record<'_>,
    common: &mut CommonAttrs,
    tally: &mut Tally,
) -> Result<Geometry> {
    let mut vertices: Vec<PolyVertex> = Vec::new();
    let mut pending_x: Option<f64> = None;
    for &p in &record.attrs {
        match p.code {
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
            40 | 41 | 43 => common.looks.width = common.looks.width.max(parse_f64_pair(p)?),
            _ => {}
        }
    }
    let polyline = Polyline::with_bulges(vertices, record.flags()? & 1 != 0);
    Ok(Geometry::Polyline(polyline))
}

/// `INSERT`（と MINSERT）を読む。
fn parse_insert(reader: &mut Reader<'_>, record: &Record<'_>) -> Result<InsertRecord> {
    let mut block = String::new();
    let (mut ix, mut iy) = (0.0, 0.0);
    let (mut sx, mut sy, mut rot_deg) = (1.0, 1.0, 0.0);
    let (mut cols, mut rows) = (1, 1);
    let (mut col_spacing, mut row_spacing) = (0.0, 0.0);
    for &p in &record.attrs {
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
            _ => {}
        }
    }
    let count = |n: i32| u32::try_from(n).unwrap_or(0).max(1);
    // 1 列・1 行なら、間隔は使わない。
    let spacing = |n: i32, spacing: f64| if n > 1 { spacing } else { 0.0 };
    let key = reader.block_number(&block);
    let insert = Point2::new(ix, iy);
    Ok(InsertRecord {
        sx,
        sy,
        cols: count(cols),
        rows: count(rows),
        col_spacing: spacing(cols, col_spacing),
        row_spacing: spacing(rows, row_spacing),
        ..InsertRecord::at(block, key, insert, deg_to_rad(rot_deg))
    })
}

/// そのままの形で読める種類の図形。ほかに、線にして読める種類（[`shapes::KINDS`]）と、文字（[`text::KINDS`]）がある。
const READABLE: [&str; 6] = ["LINE", "CIRCLE", "ARC", "POLYLINE", "LWPOLYLINE", "INSERT"];

/// 図形 1 つと、それに続く属性を `out` に足す。読まない図形は、理由ごとに数える。
///
/// `ENTITIES` とブロックの中身で**同じ関数**を使う。`is_in_block` は、ブロックの中身か。
fn parse_entity<'a>(
    reader: &mut Reader<'a>,
    record: &Record<'a>,
    is_in_block: bool,
    out: &mut Contents,
) -> Result<()> {
    if !out.tally.is_entity(record) {
        return Ok(());
    }
    let first = out.entities.len();
    if is_in_block && text::is_template(record) {
        out.tally.templates += 1;
    } else {
        parse_shape(reader, record, out)?;
    }
    if record.kind == "INSERT" {
        // 続く属性は、置いた所の座標で書いた文字。持ち主が非表示なら一緒に隠れる。
        let mut attrib = Record::default();
        while reader.read_if("ATTRIB", &mut attrib)? {
            if record.is_set(HIDDEN) {
                out.tally.hidden.add(attrib.kind);
            } else {
                parse_shape(reader, &attrib, out)?;
            }
        }
        let count = out.entities.len() - first;
        if count > 1 {
            // 参照そのものを読まなかったときは、残った属性どうしをまとめる。
            out.entities[first].followers = count - 1;
        }
    }
    Ok(())
}

/// 図形 1 つを `out` に足す。
fn parse_shape<'a>(reader: &mut Reader<'a>, record: &Record<'a>, out: &mut Contents) -> Result<()> {
    let tally = &mut out.tally;
    if record.is_set(HIDDEN) || text::is_invisible(record) {
        tally.hidden.add(record.kind);
        return Ok(());
    }
    let mut readable = READABLE.into_iter().chain(shapes::KINDS).chain(text::KINDS);
    let Some(kind) = readable.find(|kind| *kind == record.kind) else {
        tally.unread.add(record.kind);
        return Ok(());
    };

    let mut common = CommonAttrs::read(reader, record)?;
    if common.is_broken {
        tally.broken.add(kind);
        return Ok(());
    }
    reader.curves.start();
    let shape = match kind {
        "LINE" => RawShape::Geom(parse_line(record, &mut common)?),
        "CIRCLE" => RawShape::Geom(parse_circle(record)?),
        "ARC" => RawShape::Geom(parse_arc(record)?),
        "POLYLINE" => parse_polyline(reader, record, &mut common, tally)?,
        "LWPOLYLINE" => RawShape::Geom(parse_lwpolyline(record, &mut common, tally)?),
        "INSERT" => RawShape::Insert(parse_insert(reader, record)?),
        _ if text::KINDS.contains(&kind) => {
            match text::parse(&reader.text_styles, record, &mut common) {
                Outcome::Read(text) => RawShape::Geom(Geometry::Text(text)),
                Outcome::Blank => return Ok(()),
                Outcome::Broken => {
                    tally.broken.add(kind);
                    return Ok(());
                }
            }
        }
        _ => match shapes::parse(reader, record, &mut common) {
            Some(shape) => shape,
            None => {
                // 線も文字も無いマルチ引き出し線・辺を全部隠した面・真上へ伸びる作図線・輪の無い塗りは、壊れていない。
                let kinds = match kind {
                    _ if reader.curves.is_over => &mut tally.too_many,
                    "MULTILEADER" | "MLEADER" | "3DFACE" | "XLINE" | "HATCH" => &mut tally.unread,
                    _ => &mut tally.broken,
                };
                kinds.add(kind);
                return Ok(());
            }
        },
    };
    let shape = match common.ocs {
        Ocs::Identity => shape,
        Ocs::MirrorX => match shape {
            RawShape::Geom(Geometry::Text(text)) => {
                RawShape::Geom(text::mirrored(&text, &mut common))
            }
            shape => shape.mirrored(),
        },
        Ocs::Oblique => {
            tally.oblique.add(kind);
            return Ok(());
        }
    };
    let is_sound = match &shape {
        RawShape::Geom(geom) => range::is_sound(geom),
        // 頂点や面の数が壊れていると、線が 1 本も引けない。
        RawShape::Lines(lines) => !lines.is_empty() && lines.iter().all(range::is_sound),
        // 参照先の大きさが分かってから調べる。
        RawShape::Insert(_) | RawShape::Picture(..) => true,
    };
    if !is_sound {
        tally.broken.add(kind);
        return Ok(());
    }
    if matches!(kind, "ATTRIB" | "ATTDEF") || shapes::is_simplified(kind, &shape) {
        tally.simplified.add(kind);
        tally.coarse += usize::from(reader.curves.is_coarse);
    } else if matches!(shape, RawShape::Lines(_)) {
        tally.meshes += 1;
    } else if matches!(&shape, RawShape::Geom(Geometry::Text(text)) if is_split(text)) {
        tally.multiline += 1;
    }
    if kind == "HATCH" {
        match &shape {
            RawShape::Lines(_) => tally.outlined_hatches += 1,
            _ => tally.gradients += usize::from(hatch::is_gradient(shapes::hatch_data(record))),
        }
    }
    out.entities.push(RawEntity {
        kind,
        handle: record.find(5).map_or(0, |p| objects::handle(p.value)),
        shape,
        layer: common.layer,
        color: common.color,
        looks: common.looks,
        followers: 0,
    });
    Ok(())
}

/// `ENTITIES` セクションを、モデル空間の図形と用紙側の図形に分けて読む。
fn parse_entities(reader: &mut Reader<'_>, out: &mut Parsed) -> Result<()> {
    let mut record = Record::default();
    while let Some(p) = reader.next_record()? {
        record.read(reader, p.value)?;
        let space = if record.is_set(ON_PAPER) {
            &mut out.paper
        } else {
            &mut out.model
        };
        parse_entity(reader, &record, false, space)?;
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
    let mut record = Record::default();
    reader.read_attrs(&mut record.attrs)?;
    for &p in &record.attrs {
        match p.code {
            2 => name = Some(encoding::unescape(p.value)),
            3 => alt_name = Some(encoding::unescape(p.value.trim())),
            70 => flags = parse_i32_pair(p)?,
            10 => bx = parse_f64_pair(p)?,
            20 => by = parse_f64_pair(p)?,
            _ => {}
        }
    }
    let name = name.or(alt_name).unwrap_or_default();
    let mut block = BlockRecord {
        key: reader.block_number(&name),
        name,
        flags,
        base: Point2::new(bx, by),
        contents: Contents::default(),
    };

    // 用紙の図形は図面に入れないので、種類を数えるだけ。
    let is_layout = build::is_layout_block(&block.name);
    while reader.next.is_some_and(|p| p.value != "BLOCK") {
        let Some(p) = reader.next_record()?.filter(|p| p.value != "ENDBLK") else {
            break;
        };
        record.read(reader, p.value)?;
        let contents = &mut block.contents;
        if !is_layout {
            parse_entity(reader, &record, true, contents)?;
        } else if contents.tally.is_entity(&record) {
            contents.tally.unread.add(record.kind);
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
    let mut reader = Reader::new(&text[..cut.unwrap_or(text.len())], &limits)?;
    let mut parsed = Parsed::default();
    let mut has_entities = false;

    while let Some(p) = reader.next_pair()? {
        if (p.code, p.value) != (0, "SECTION") {
            continue;
        }
        match reader.next.map(|name| name.value) {
            Some("HEADER") => parse_header(&mut reader, &mut parsed)?,
            Some("TABLES") => parse_tables(&mut reader, &mut parsed)?,
            Some("BLOCKS") => parse_blocks(&mut reader, &mut parsed.blocks)?,
            Some("ENTITIES") => {
                has_entities = true;
                parse_entities(&mut reader, &mut parsed)?;
            }
            Some("OBJECTS") => objects::parse(&mut reader, &mut parsed.objects)?,
            Some("CLASSES" | "THUMBNAILIMAGE" | "ACDSDATA") => {}
            // 名前が壊れている。中身は読めない。
            _ => reader.broken += 1,
        }
    }

    if cut.is_some() && parsed.model.kinds().count() + parsed.paper.kinds().count() == 0 {
        return Err(CadError::Parse {
            line: text.lines().count().max(1),
            message: "ファイルが途中で終わっていて（終わりの印の EOF がありません）、図形を 1 つも\
                      読めませんでした"
                .to_owned(),
        });
    }
    parsed.layer_names = reader.layer_names();
    let mut report = build::build_document(parsed, limits)?;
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
