//! DXF のバイト列を文字列にする（ADR-0070）。書く側は [`CodePage`]（ADR-0076）。
//!
//! R2007（AC1021）以降は UTF-8、それより前は `$DWGCODEPAGE` の文字コードで書く決まりだが、実物は
//! 守っていない（古い版を名乗る UTF-8、指定の無いシフト JIS）。そこで、1 つのファイルを 1 つの
//! 文字コードとして、次の順で決める。
//!
//! 1. 先頭に BOM があれば、それが示すもの（UTF-8 / UTF-16）
//! 2. 全部が正しい UTF-8 なら UTF-8。**版は見ない**（例外は [`is_only_kana`]）
//! 3. `$DWGCODEPAGE` の文字コード。ただし、2 バイトの文字コードで全部読めるとき以外は中身も見て、
//!    少し壊れた UTF-8（[`is_mostly_utf8`]）なら UTF-8
//! 4. 指定が無い・知らない・合わないときは推測する。日本語らしい字があればシフト JIS、
//!    無ければ Windows-1252。推測したことは警告に出す
//!
//! 中身を見て決めるときは、ASCII 以外の文字が続く並びごとに、**同じものは 1 回だけ数える**。図面では同じ
//! レイヤ名が図形の数だけ繰り返されるので、延べ数で数えると、たまたま UTF-8 としても読める名前 1 つ
//! （`ﾚｲﾔｰ`）が残りの全部に勝ってしまう。
//!
//! 読めないバイトは `U+FFFD` にバイトの番号を添えて続ける（`�8F`）。番号を残すのは、読めない字だけが
//! 違う 2 つの名前が同じ名前になって、別のレイヤが 1 つにまとまるのを防ぐため（Issue #110）。

use std::borrow::Cow;
use std::collections::HashSet;
use std::fmt::Write as _;
use std::sync::OnceLock;

/// 変換表。`tools/make_codepages.py` が Python の標準のコーデックから作る（形もそこに書いてある）。
static TABLES: &[u8] = include_bytes!("codepages.bin");

/// 表のある文字コード。人に見せる名前と、`$DWGCODEPAGE` での書き方（[`page_by_name`] でそろえた形）。
///
/// `tools/make_codepages.py` の `PAGES` と同じ順。先頭の 4 つが 2 バイト文字を持つ。
const PAGES: [(&str, &[&str]); 20] = [
    ("シフト JIS（cp932）", &["932", "SJIS", "SHIFTJIS"]),
    ("cp936（中国語・簡体字）", &["936", "GBK", "GB2312"]),
    ("cp949（韓国語）", &["949", "KSC5601"]),
    ("cp950（中国語・繁体字）", &["950", "BIG5"]),
    ("Windows-1250（中央ヨーロッパ）", &["1250"]),
    ("Windows-1251（キリル文字）", &["1251"]),
    ("Windows-1252（西ヨーロッパ）", &["1252"]),
    ("Windows-1253（ギリシャ語）", &["1253"]),
    ("Windows-1254（トルコ語）", &["1254"]),
    ("Windows-1255（ヘブライ語）", &["1255"]),
    ("Windows-1256（アラビア語）", &["1256"]),
    ("Windows-1257（バルト諸国）", &["1257"]),
    ("Windows-1258（ベトナム語）", &["1258"]),
    ("Windows-874（タイ語）", &["874"]),
    ("cp437（DOS）", &["437"]),
    ("cp850（DOS・西ヨーロッパ）", &["850"]),
    ("cp852（DOS・中央ヨーロッパ）", &["852"]),
    ("cp866（DOS・キリル文字）", &["866"]),
    ("ISO-8859-1（西ヨーロッパ）", &["88591", "LATIN1"]),
    ("Mac Roman", &["MACROMAN", "MACINTOSH"]),
];

/// 推測で使うページ（[`PAGES`] の添字）。
const SHIFT_JIS: usize = 0;
const WINDOWS_1252: usize = 6;

/// 2 バイト文字を持つページの数。
const DOUBLE_PAGES: usize = 4;
/// 1 バイト目の表の大きさ（0x80〜0xFF）。
const SINGLES: usize = 0x80;
/// 2 バイト文字の表の大きさ（1 バイト目 0x81〜0xFE、2 バイト目 0x40〜0xFE）。
const LEADS: usize = 0x7E;
const TRAILS: usize = 0xBF;
/// 1 バイト目の表で、2 バイト文字の 1 バイト目を表す値。0 は読めないバイト。
const LEAD: u16 = 1;

/// 壊れたバイト 1 つを、文字コードを決める証拠いくつぶんの反証とみるか。
///
/// 長さの上限で切られて最後の 1 文字だけ壊れた名前があるとき、ファイルの全部を別の文字コードで
/// 読まないための比。でたらめなバイトでも、たまたま「読めて」しまう字があるので、1 では足りない。
const BROKEN_WEIGHT: usize = 4;

/// 名乗っている 2 バイトの文字コードで全部読めるときに、[`BROKEN_WEIGHT`] の代わりに使う値。
///
/// 名乗りのほうが確からしいので、よほど UTF-8 に見えるときだけ疑う。長い名前が途中で切れた UTF-8 は、
/// たまたま 2 バイトの文字コードとしても全部読めることがある。
const BROKEN_WEIGHT_IF_READABLE: usize = 10;

/// 文字コードを決めるために見る、違う並びの数の上限。
///
/// 決め手には多すぎるほどの数で、でたらめなバイトの大きなファイルに時間とメモリを使わないためのもの。
const MAX_RUNS: usize = 10_000;

/// 半角カナがこの数だけ続けば、日本語の証拠とみなす。
///
/// 半角カナは Windows-1252 では `°` `±` `Ø` やアクセントつきの大文字にあたる。西欧の図面では 1 文字か、
/// `ÇÃO` のように 2 文字までしか続かない。
const KANA_RUN: usize = 4;

/// 文字列にした結果。
pub(super) struct Decoded<'a> {
    pub text: Cow<'a, str>,
    /// 読んだ文字コードの、人に見せる名前。
    pub encoding: &'static str,
    /// 文字が化けたかもしれないときの警告。
    pub warnings: Vec<String>,
}

/// 文字コードを決めて、文字列にする。
pub(super) fn decode(bytes: &[u8]) -> Decoded<'_> {
    if let Some(body) = bytes.strip_prefix(b"\xEF\xBB\xBF") {
        return Decoded::new("UTF-8", decode_utf8(body), None);
    }
    if let Some(body) = bytes.strip_prefix(b"\xFF\xFE") {
        return Decoded::new("UTF-16", decode_utf16(body, u16::from_le_bytes), None);
    }
    if let Some(body) = bytes.strip_prefix(b"\xFE\xFF") {
        return Decoded::new("UTF-16", decode_utf16(body, u16::from_be_bytes), None);
    }
    let name = declared(bytes);
    let known = name.as_deref().and_then(page_by_name);
    // 最後の 1 文字の途中で切れているものも、正しい UTF-8 とみなす。
    let is_utf8 = !std::str::from_utf8(bytes).is_err_and(|e| e.error_len().is_some());
    if is_utf8 && !(known == Some(SHIFT_JIS) && is_only_kana(bytes)) {
        return Decoded::new("UTF-8", decode_utf8(bytes), None);
    }
    let known = known.map(|page| (page, decode_page(page, bytes)));
    // 2 バイトの文字コードを名乗り、そのとおりに全部読めるなら、ほとんど疑わない。1 バイトの文字コードは、
    // 中身が何でもほとんど読めてしまうので、読めたことは証拠にならない。
    let weight = match known {
        Some((page, (_, 0))) if page < DOUBLE_PAGES => BROKEN_WEIGHT_IF_READABLE,
        _ => BROKEN_WEIGHT,
    };
    // 正しい UTF-8 なのにここへ来るのは、上でシフト JIS の半角カナと決めたもの。
    if !is_utf8 && is_mostly_utf8(bytes, weight) {
        return Decoded::new("UTF-8", decode_utf8(bytes), None);
    }
    if let Some((page, decoded)) = known {
        // 指定を疑うのは、1 バイトの文字コードを名乗るのに読めないバイトがあり、中身が日本語らしいときだけ。
        if decoded.1 == 0 || page < DOUBLE_PAGES || !looks_like_shift_jis(bytes) {
            return Decoded::new(PAGES[page].0, decoded, None);
        }
    }
    let why = match name {
        None => "文字コードの指定が無い図面なので".to_owned(),
        Some(name) => format!("図面の文字コードの指定「{name}」では読めないので"),
    };
    let page = if looks_like_shift_jis(bytes) {
        SHIFT_JIS
    } else {
        WINDOWS_1252
    };
    Decoded::new(PAGES[page].0, decode_page(page, bytes), Some(why))
}

impl<'a> Decoded<'a> {
    fn new(
        encoding: &'static str,
        (text, broken): (Cow<'a, str>, usize),
        guess: Option<String>,
    ) -> Self {
        let mut warnings = Vec::new();
        // `UTF-8` のように半角で終わる名前の後ろにだけ、空白を挟む。
        let gap = if encoding.is_ascii() { " " } else { "" };
        if let Some(why) = guess {
            warnings.push(format!(
                "{why}、{encoding}{gap}として読み込みました。レイヤ名などの文字が化けているかもしれません"
            ));
        }
        if broken > 0 {
            warnings.push(format!(
                "{encoding}{gap}として読めない文字が {broken} 個あり、「{}」とバイトの番号に置き換えました",
                char::REPLACEMENT_CHARACTER
            ));
        }
        Self {
            text,
            encoding,
            warnings,
        }
    }
}

/// `$DWGCODEPAGE` の値から [`PAGES`] の添字を引く。`ANSI_932`・`dos932`・`8859_1`・`MAC-ROMAN` の
/// ような書き方の揺れは、英数字だけの大文字にし、頭の種類の名前を外してそろえる。
fn page_by_name(name: &str) -> Option<usize> {
    let key: String = name
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_uppercase())
        .collect();
    let key = ["ANSI", "DOS", "WINDOWS", "CP", "ISO"]
        .iter()
        .find_map(|kind| key.strip_prefix(kind))
        .unwrap_or(&key);
    PAGES.iter().position(|(_, names)| names.contains(&key))
}

/// ヘッダの `$DWGCODEPAGE` の値。無い・空なら `None`。
fn declared(bytes: &[u8]) -> Option<String> {
    let end = line_end(bytes);
    let mut lines = bytes.split(|&b| b == end).map(<[u8]>::trim_ascii);
    // ヘッダは先頭のセクションなので、最初の ENDSEC より後ろは見ない。
    lines
        .by_ref()
        .take_while(|line| *line != b"ENDSEC")
        .find(|line| *line == b"$DWGCODEPAGE")?;
    // 次の行はグループコード（3）、その次が値。
    let name = String::from_utf8_lossy(lines.nth(1)?);
    let name: String = name.chars().take(32).collect();
    (!name.is_empty()).then_some(name)
}

/// 行の区切り。`\n` が 1 つも無いファイル（昔の Mac の形）だけ `\r`。
pub(super) fn line_end(bytes: &[u8]) -> u8 {
    if bytes.contains(&b'\n') {
        b'\n'
    } else {
        b'\r'
    }
}

/// 壊れた所が少しだけある UTF-8 とみなすか。`weight` は壊れた所 1 つの重み。
fn is_mostly_utf8(bytes: &[u8], weight: usize) -> bool {
    let mut runs = HashSet::new();
    for run in bytes.split(u8::is_ascii).filter(|run| !run.is_empty()) {
        runs.insert(run);
        if runs.len() == MAX_RUNS {
            break;
        }
    }
    let (mut chars, mut broken) = (0, 0);
    for chunk in runs.iter().flat_map(|run| run.utf8_chunks()) {
        chars += chunk.valid().chars().count();
        broken += usize::from(!chunk.invalid().is_empty());
    }
    chars > broken * weight
}

/// ASCII のほかは半角カナだけで、続けて並ぶ所があるか。
///
/// 半角カナの名前は、たまたま UTF-8 としても正しいことがある（`ﾚｲﾔｰ` は U+06B2 と U+0530 になる）。
/// 逆に、UTF-8 の `m²` や `Instalações` も半角カナとして読めるので、これだけでシフト JIS とは決めず、
/// 図面がシフト JIS を名乗っているときにだけ使う。
fn is_only_kana(bytes: &[u8]) -> bool {
    bytes.iter().all(|b| matches!(b, 0x00..=0x7F | 0xA1..=0xDF)) && looks_like_shift_jis(bytes)
}

/// 日本語のシフト JIS らしいか。
///
/// シフト JIS は読めないバイトが少なく、西欧の文字もたいてい「矛盾なく」読めてしまう（`45°` は `45ｰ`、
/// `don’t` は `don` と漢字 1 文字になる）。そこで ASCII 以外の文字が続く所ごとに、日本語にしか無い並びと、
/// 西欧の文字らしい並び（1 文字だけ挟まる）を数えて、多いほうに決める。
///
/// 同じ数なら、読めない字の少ないほう（2 バイト目が ASCII の `図` や `×` は、1 文字だけでは西欧の文字と
/// 区別がつかないが、Windows-1252 に無いバイトを含む）。
fn looks_like_shift_jis(bytes: &[u8]) -> bool {
    let (mut japanese, mut western) = (0, 0);
    let mut seen = HashSet::new();
    let mut rest = bytes;
    while let Some(start) = rest.iter().position(|b| !b.is_ascii()) {
        if seen.len() == MAX_RUNS {
            break;
        }
        let run = &rest[start..];
        rest = run;
        // かな・全角の記号・よく使う漢字（1 バイト目が 0x81〜0x9F）の数、半角カナの数、読めない数。
        let (mut chars, mut common, mut kana, mut broken) = (0, 0, 0, 0);
        let mut last = 0;
        while let Some(&lead) = rest.first().filter(|b| !b.is_ascii()) {
            let (c, used) = next_char(SHIFT_JIS, rest);
            chars += 1;
            match c {
                // 外字の領域は、どんなバイトの並びでも「読めて」しまうので、壊れているのと同じに扱う。
                None | Some('\u{80}'..='\u{9F}' | '\u{E000}'..='\u{F8FF}') => broken += 1,
                Some('ｦ'..='ﾟ') => kana += 1,
                Some(_) if used == 2 && lead <= 0x9F => common += 1,
                Some(_) => {}
            }
            last = rest[used - 1];
            rest = &rest[used..];
        }
        if !seen.insert(&run[..run.len() - rest.len()]) {
            continue;
        }
        if chars > 1 || !last.is_ascii() {
            japanese += common;
        }
        if kana >= KANA_RUN {
            japanese += kana;
        }
        if chars == 1 && common == 0 {
            western += 1;
        }
        western += broken * BROKEN_WEIGHT;
    }
    if japanese == western {
        return decode_page(SHIFT_JIS, bytes).1 < decode_page(WINDOWS_1252, bytes).1;
    }
    japanese > western
}

/// 読めないバイトの代わりを書く。
fn push_broken(out: &mut String, bytes: &[u8]) {
    out.push(char::REPLACEMENT_CHARACTER);
    for b in bytes {
        let _ = write!(out, "{b:02X}");
    }
}

fn decode_utf8(bytes: &[u8]) -> (Cow<'_, str>, usize) {
    if let Ok(text) = std::str::from_utf8(bytes) {
        return (Cow::Borrowed(text), 0);
    }
    let mut out = String::with_capacity(bytes.len());
    let mut broken = 0;
    for chunk in bytes.utf8_chunks() {
        out.push_str(chunk.valid());
        if !chunk.invalid().is_empty() {
            push_broken(&mut out, chunk.invalid());
            broken += 1;
        }
    }
    (Cow::Owned(out), broken)
}

fn decode_utf16(bytes: &[u8], unit: fn([u8; 2]) -> u16) -> (Cow<'_, str>, usize) {
    let units = bytes.as_chunks::<2>().0.iter().copied().map(unit);
    let mut out = String::with_capacity(bytes.len());
    let mut broken = 0;
    for c in char::decode_utf16(units) {
        match c {
            Ok(c) => out.push(c),
            Err(e) => {
                push_broken(&mut out, &e.unpaired_surrogate().to_be_bytes());
                broken += 1;
            }
        }
    }
    (Cow::Owned(out), broken)
}

fn decode_page(page: usize, bytes: &[u8]) -> (Cow<'_, str>, usize) {
    let mut out = String::with_capacity(bytes.len());
    let mut broken = 0;
    let mut rest = bytes;
    while let Some(&first) = rest.first() {
        if first.is_ascii() {
            out.push(char::from(first));
            rest = &rest[1..];
            continue;
        }
        let (c, used) = next_char(page, rest);
        match c {
            Some(c) => out.push(c),
            None => {
                push_broken(&mut out, &rest[..used]);
                broken += 1;
            }
        }
        rest = &rest[used..];
    }
    (Cow::Owned(out), broken)
}

/// 0x80 以上で始まる 1 文字を表から引く。文字（読めなければ `None`）と、使うバイト数を返す。
fn next_char(page: usize, bytes: &[u8]) -> (Option<char>, usize) {
    let unit = |index: usize| u16::from_le_bytes([TABLES[2 * index], TABLES[2 * index + 1]]);
    let char_at = |unit: u16| char::from_u32(u32::from(unit)).filter(|_| unit != 0);
    let lead = usize::from(bytes[0]);
    let single = unit(page * SINGLES + lead - 0x80);
    if single != LEAD {
        return (char_at(single), 1);
    }
    let Some(&trail @ 0x40..=0xFE) = bytes.get(1) else {
        return (None, 1);
    };
    let cell = (lead - 0x81) * TRAILS + usize::from(trail) - 0x40;
    match char_at(unit(PAGES.len() * SINGLES + page * LEADS * TRAILS + cell)) {
        // 壊れたのは 1 バイト目だけとみて、続く ASCII の文字は残す。
        None if trail.is_ascii() => (None, 1),
        c => (c, 2),
    }
}

/// 名前の中の `\U+XXXX`（Unicode の番号）と `\M+nXXXX`（n 番の文字コードの 2 バイト文字）を、
/// その文字に直す。
///
/// ファイルの文字コードに無い字は、こう書くことになっている。形の違うもの・文字にならないもの・
/// 制御文字になるものは、そのまま残す。`%%d` などは文字の図形だけの記号で、名前では解釈しない。
pub(super) fn unescape(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut rest = name;
    while let Some(at) = rest.find('\\') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let (c, used) = escaped_char(rest)
            .filter(|(c, _)| !c.is_control())
            .unwrap_or(('\\', 1));
        out.push(c);
        rest = &rest[used..];
    }
    out.push_str(rest);
    out
}

/// `text` の先頭が、[`unescape`] で別の字に直る書き方か。
pub(super) fn is_escape(text: &str) -> bool {
    escaped_char(text).is_some()
}

/// 先頭の `\U+XXXX` / `\M+nXXXX` が表す文字と、その長さ。
pub(super) fn escaped_char(text: &str) -> Option<(char, usize)> {
    let hex = |at: usize| {
        let digits = text.get(at..at + 4)?;
        let all_hex = digits.bytes().all(|b| b.is_ascii_hexdigit());
        u16::from_str_radix(digits, 16).ok().filter(|_| all_hex)
    };
    if text.starts_with("\\U+") {
        let unit = hex(3)?;
        if let Some(c) = char::from_u32(u32::from(unit)) {
            return Some((c, 7));
        }
        // BMP の外の文字は、2 つ続けて書く（サロゲートペア）。
        let low = hex(10).filter(|_| text[7..].starts_with("\\U+"))?;
        let c = char::decode_utf16([unit, low]).next()?.ok()?;
        return Some((c, 14));
    }
    let page = match text.strip_prefix("\\M+")?.bytes().next()? {
        b'1' => 0,
        b'2' => 3,
        b'3' => 2,
        b'5' => 1,
        _ => return None,
    };
    let code = hex(4).filter(|code| *code >= 0x8000)?;
    match next_char(page, &code.to_be_bytes()) {
        (Some(c), 2) => Some((c, 8)),
        _ => None,
    }
}

// ---- 書く側 -------------------------------------------------------------------

/// 書き出すファイルの文字コード（ADR-0076）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct CodePage {
    /// [`PAGES`] の添字。
    page: usize,
    /// 文字コードにある字も、ASCII のほかは全部 `\U+XXXX` で書くか。
    escape_all: bool,
}

/// cp932 に無いが、見た目の同じ字が cp932 にあるもの。`\U+XXXX` にせず、その字で書く。
///
/// 多くは、同じ記号に Windows とほかの環境が違う番号を当てているもの（`〜` は U+301C と U+FF5E）。
const LOOKALIKES: [(char, char); 9] = [
    ('\u{301C}', '\u{FF5E}'), // 〜 → ～
    ('\u{2212}', '\u{FF0D}'), // − → －
    ('\u{2016}', '\u{2225}'), // ‖ → ∥
    ('\u{2014}', '\u{2015}'), // — → ―
    ('\u{00A2}', '\u{FFE0}'), // ¢ → ￠
    ('\u{00A3}', '\u{FFE1}'), // £ → ￡
    ('\u{00AC}', '\u{FFE2}'), // ¬ → ￢
    ('\u{00A5}', '\u{FFE5}'), // ¥ → ￥
    ('\u{203E}', '\u{FFE3}'), // ‾ → ￣
];

impl CodePage {
    /// 図面の中の名前を書く文字コードを決める。ASCII だけなら、名乗る必要が無いので `None`。
    ///
    /// 1. cp932 で全部書ければ cp932
    /// 2. だめで、cp1252 で全部書ければ cp1252（西欧の図面の `é` を、そのまま書き戻す）
    /// 3. どちらでもなければ cp932 にして、無い字は [`Self::fit`] が書き換える
    ///
    /// どれも、[`decode`] が同じ文字に読み戻すことを、実際に読ませて確かめる。2 は名前が UTF-8 にも
    /// 見えるとき（`Ã©`）に 3 へ回す。cp932 は [`Self::note`] があるのでまず読み違えないが、
    /// UTF-8 にも見える半角カナの名前（`ﾆｯ`）が百も並ぶと負けるので、そのときだけ全部を `\U+XXXX` で書く。
    pub fn for_names(names: &[String]) -> Option<Self> {
        if names.iter().all(|name| name.is_ascii()) {
            return None;
        }
        let [japanese, western] = [SHIFT_JIS, WINDOWS_1252].map(|page| Self {
            page,
            escape_all: false,
        });
        let chars = names.iter().flat_map(|name| name.chars());
        let has_all = |page: Self| chars.clone().all(|c| c.is_ascii() || page.has(c));
        if !has_all(japanese) && has_all(western) && western.reads_back(names) {
            return Some(western);
        }
        Some(Self {
            escape_all: !japanese.reads_back(names),
            ..japanese
        })
    }

    /// `c`（ASCII 以外）が、この文字コードにあるか。
    fn has(self, c: char) -> bool {
        code_of(self.page, c).is_some()
    }

    /// `$DWGCODEPAGE` に書く名前。
    pub fn name(self) -> &'static str {
        match self.page {
            WINDOWS_1252 => "ANSI_1252",
            _ => "ANSI_932",
        }
    }

    /// ファイルの先頭に注釈として書く文。cp932 のときだけ。
    ///
    /// cp932 の短い名前には、正しい UTF-8 にも見えるものがある（`ﾆｯ` は `Ư` になる）。名乗りだけでは
    /// [`decode`] が UTF-8 と読むので、UTF-8 としては壊れている文を必ず 1 つ入れておく。
    pub fn note(self) -> Option<&'static str> {
        (self.page == SHIFT_JIS).then_some("ymcad で書き出した図面")
    }

    /// 名前を、この文字コードで書ける形にする。**名前の重なりを見る前に通す**（`〜` と `～` が同じ字になる）。
    ///
    /// 無い字は、見た目の同じ字（[`LOOKALIKES`]）か、`\U+XXXX`（読む側は [`unescape`]）にする。
    /// 制御文字は、`\U+XXXX` で書いても読む側が字に直さないので、`_` にする。
    pub fn fit(self, name: &str) -> String {
        let mut out = String::with_capacity(name.len());
        for c in name.chars() {
            let c = match LOOKALIKES.iter().find(|(from, _)| *from == c) {
                Some((_, to)) if !self.has(c) => *to,
                _ => c,
            };
            if c.is_ascii() {
                out.push(c);
            } else if c.is_control() {
                out.push('_');
            } else if self.has(c) && !self.escape_all {
                out.push(c);
            } else {
                for unit in c.encode_utf16(&mut [0; 2]) {
                    let _ = write!(out, "\\U+{unit:04X}");
                }
            }
        }
        out
    }

    /// この文字コードのバイト列にする。`text` の中の名前は [`Self::fit`] を通してあること。
    pub fn encode(self, text: &str) -> Vec<u8> {
        let mut out = Vec::with_capacity(text.len());
        let mut rest = text;
        // 図面のほとんどは ASCII なので、続く所をまとめて写す。
        while let Some(at) = rest.bytes().position(|b| !b.is_ascii()) {
            out.extend_from_slice(&rest.as_bytes()[..at]);
            let mut chars = rest[at..].chars();
            let code = chars.next().and_then(|c| code_of(self.page, c));
            let [high, low] = code.unwrap_or(u16::from(b'?')).to_be_bytes();
            out.extend((high != 0).then_some(high));
            out.push(low);
            rest = chars.as_str();
        }
        out.extend_from_slice(rest.as_bytes());
        out
    }

    /// `names` をこの文字コードで書いたファイルを、[`decode`] が同じ文字に読み戻すか。
    ///
    /// 読む側が文字コードを決めるときに見るのは、注釈と名乗りと、違う名前だけ。図形は要らない。
    fn reads_back(self, names: &[String]) -> bool {
        let mut text = format!(
            "999\n{}\n9\n$DWGCODEPAGE\n3\n{}\n0\nENDSEC\n",
            self.note().unwrap_or_default(),
            self.name()
        );
        for name in names {
            text.push_str(&self.fit(name));
            text.push('\n');
        }
        decode(&self.encode(&text)).text == text
    }
}

/// cp932 で書いたときの、名前のバイト数（無い字は `\U+XXXX` の 7 バイト）。
pub(super) fn cp932_len(name: &str) -> usize {
    let page = CodePage {
        page: SHIFT_JIS,
        escape_all: false,
    };
    page.encode(&page.fit(name)).len()
}

/// `page` での `c`（ASCII 以外）の番号。1 バイトの字は 0xFF まで。無ければ `None`。
fn code_of(page: usize, c: char) -> Option<u16> {
    static REVERSED: [OnceLock<Vec<u16>>; PAGES.len()] = [const { OnceLock::new() }; PAGES.len()];
    let codes = REVERSED[page].get_or_init(|| reverse(page));
    let code = *codes.get(u32::from(c) as usize)?;
    (code != 0).then_some(code)
}

/// 読む側の表を逆に引いたもの。添字は Unicode の番号（U+FFFF まで）で、0 は無い字。
///
/// cp932 には、番号が 2 つ以上ある字が 396 ある（NEC と IBM の機種依存文字）。いちばん小さい番号にする。
/// Python の `cp932` も同じ（`tools/make_codepages.py --check` が全部の字で確かめる）。
fn reverse(page: usize) -> Vec<u16> {
    let mut codes = vec![0; 0x1_0000];
    let mut add = |bytes: &[u8], code: u16| {
        let (Some(c), used) = next_char(page, bytes) else {
            return;
        };
        match codes.get_mut(u32::from(c) as usize) {
            Some(slot @ 0) if used == bytes.len() => *slot = code,
            _ => {}
        }
    };
    for first in 0x80..=0xFF {
        add(&[first], u16::from(first));
    }
    if page < DOUBLE_PAGES {
        for code in 0x8000..=0xFFFF_u16 {
            add(&code.to_be_bytes(), code);
        }
    }
    codes
}

/// cp932 にある字の全部（ASCII を除く）。
#[cfg(test)]
pub(super) fn cp932_chars() -> Vec<char> {
    let chars = '\u{80}'..='\u{FFFF}';
    chars.filter(|c| code_of(SHIFT_JIS, *c).is_some()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `$DWGCODEPAGE` に `declared` を書いた、レイヤ名 `name` のテキスト。
    fn dxf(declared: Option<&str>, name: &[u8]) -> Vec<u8> {
        let mut out = b"  0\r\nSECTION\r\n  2\r\nHEADER\r\n".to_vec();
        if let Some(d) = declared {
            out.extend(format!("  9\r\n$DWGCODEPAGE\r\n  3\r\n{d}\r\n").bytes());
        }
        out.extend(b"  0\r\nENDSEC\r\n  8\r\n");
        out.extend(name);
        out.extend(b"\r\n");
        out
    }

    /// 最後の行（レイヤ名）と、文字コードの名前と、警告。
    fn read(bytes: &[u8]) -> (String, &'static str, Vec<String>) {
        let d = decode(bytes);
        let last = d.text.lines().last().unwrap().to_owned();
        (last, d.encoding, d.warnings)
    }

    /// 表の全部の符号位置が、Python のコーデックと同じ文字になる。
    ///
    /// 要約値は `tools/make_codepages.py` が表ではなくコーデックから求めたもの。名前から引くので、
    /// `PAGES` の並びが表とずれても落ちる。
    #[test]
    fn every_code_point_matches_the_python_codec() {
        let expected: [(&str, u64); 20] = [
            ("ANSI_932", 0xa049_accd_9658_9cc5),
            ("ANSI_936", 0x4964_6c2e_25d1_291d),
            ("ANSI_949", 0xe1f8_d97e_cd01_43da),
            ("ANSI_950", 0xd426_cf71_23fa_822a),
            ("ANSI_1250", 0x599b_a0e7_cad1_6366),
            ("ANSI_1251", 0x731f_8f3c_b22e_4b47),
            ("ANSI_1252", 0xc7d2_82e1_952e_70aa),
            ("ANSI_1253", 0x0f67_f51c_96ac_7e68),
            ("ANSI_1254", 0x127b_a4d8_b9e3_79d4),
            ("ANSI_1255", 0x9e27_6e1f_1ece_d257),
            ("ANSI_1256", 0x4671_1c5e_8a2a_8f88),
            ("ANSI_1257", 0xae60_6605_a49f_7b20),
            ("ANSI_1258", 0xf575_fece_05a9_623c),
            ("ANSI_874", 0xa9d6_0fb0_8311_536c),
            ("DOS437", 0xd7d3_975a_4e31_0f51),
            ("DOS850", 0x2982_d8db_b3a6_dc5d),
            ("DOS852", 0x995a_e91d_989c_288a),
            ("DOS866", 0x68e3_0d59_366d_3725),
            ("ISO8859-1", 0x841d_9f1f_592b_6a25),
            ("MAC-ROMAN", 0x3b42_1ad1_87a4_a9c5),
        ];
        assert_eq!(
            TABLES.len(),
            2 * (PAGES.len() * SINGLES + DOUBLE_PAGES * LEADS * TRAILS)
        );
        for (name, want) in expected {
            let page = page_by_name(name).unwrap_or_else(|| panic!("{name} の表が無い"));
            // ちょうど `bytes` 全部で 1 文字になるときの符号位置（ならなければ 0）。
            let whole = |bytes: &[u8]| match next_char(page, bytes) {
                (Some(c), used) if used == bytes.len() => u32::from(c),
                _ => 0,
            };
            let mut hash = 0xcbf2_9ce4_8422_2325_u64;
            let mut add = |unit: u32| {
                for b in u16::try_from(unit).unwrap().to_le_bytes() {
                    hash = (hash ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
                }
            };
            for first in 0x80..=0xFF {
                add(whole(&[first]));
                if page < DOUBLE_PAGES {
                    (0..=0xFF).for_each(|second| add(whole(&[first, second])));
                }
            }
            assert_eq!(hash, want, "{name}");
        }
    }

    /// 書く側も、全部の字が Python のコーデックと同じ番号になる。番号が 2 つ以上ある字の選び方も同じ。
    ///
    /// 要約値は `tools/make_codepages.py` の「書く側」。読み戻すと別の字になるもの（`〜` → `～`）は 0。
    #[test]
    fn every_character_gets_the_same_code_as_the_python_codec() {
        for (name, want) in [
            ("ANSI_932", 0x263c_bd5a_22ad_3927_u64),
            ("ANSI_1252", 0xdbf1_d0ac_ed0c_192b),
        ] {
            let page = page_by_name(name).unwrap();
            let codes = ('\u{80}'..='\u{FFFF}').map(|c| code_of(page, c).unwrap_or(0));
            let bytes = codes.flat_map(u16::to_le_bytes);
            let hash = bytes.fold(0xcbf2_9ce4_8422_2325, |hash, b| {
                (hash ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
            });
            assert_eq!(hash, want, "{name}");
        }
    }

    /// 間違えやすい字の見本。2 バイト目が `\` の字・波線とハイフン・半角カナ・機種依存文字。
    #[test]
    fn tricky_shift_jis_characters() {
        let bytes = b"\x95\x5C\x83\x5C\x8F\x5C\x94\x5C \x81\x60\x81\x7C\x81\x5C \xDA\xB2\xD4 \x87\x40\x87\x8A\xFB\xFC";
        let (name, encoding, warnings) = read(&dxf(Some("ANSI_932"), bytes));
        assert_eq!(name, "表ソ十能 ～－― ﾚｲﾔ ①㈱髙");
        assert_eq!(encoding, "シフト JIS（cp932）");
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn bom_decides_the_encoding() {
        let text = String::from_utf8(dxf(Some("ANSI_1252"), "壁𠮷".as_bytes())).unwrap();
        let utf16 = |to: fn(u16) -> [u8; 2]| text.encode_utf16().flat_map(to).collect::<Vec<_>>();
        for (bom, body, encoding) in [
            (&b"\xEF\xBB\xBF"[..], text.clone().into_bytes(), "UTF-8"),
            (b"\xFF\xFE", utf16(u16::to_le_bytes), "UTF-16"),
            (b"\xFE\xFF", utf16(u16::to_be_bytes), "UTF-16"),
        ] {
            let d = decode(&[bom, &body].concat()).text.into_owned();
            assert_eq!(d, text, "{encoding}");
            assert_eq!(decode(&[bom, &body].concat()).encoding, encoding);
        }
    }

    /// UTF-8 として読めれば、古い版の指定があっても UTF-8。
    #[test]
    fn valid_utf8_wins_over_the_declared_code_page() {
        let (name, encoding, warnings) = read(&dxf(Some("ANSI_932"), "壁・ソ".as_bytes()));
        assert_eq!((name.as_str(), encoding), ("壁・ソ", "UTF-8"));
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    /// UTF-8 としても正しい半角カナ。シフト JIS を名乗る図面でだけ、半角カナとして読む。
    #[test]
    fn half_width_kana_that_is_also_valid_utf8() {
        let name = |declared, bytes: &[u8]| read(&dxf(declared, bytes)).0;
        let kana = b"\xDA\xB2\xD4\xB01";
        assert!(std::str::from_utf8(kana).is_ok());
        assert_eq!(name(Some("ANSI_932"), kana), "ﾚｲﾔｰ1");
        // シフト JIS を名乗っていても、記号 1 つや、半角カナに無いバイトのあるものは UTF-8。
        for text in ["45°", "m²", "±0", "Ø45 План"] {
            assert_eq!(name(Some("ANSI_932"), text.as_bytes()), text);
        }
        for text in ["Instalações", "дом"] {
            assert_eq!(name(None, text.as_bytes()), text);
        }
    }

    /// `$DWGCODEPAGE` の書き方の揺れ。
    #[test]
    fn declared_names_are_matched_loosely() {
        for (name, bytes, want) in [
            ("ANSI_932", &b"\x95\xC7"[..], "壁"),
            ("dos932", b"\x95\xC7", "壁"),
            ("ansi_1252", b"\xB0", "°"),
            ("ANSI_1251", b"\xCF", "П"),
            ("ANSI_936", b"\xB2\xE3", "层"),
            ("ANSI_949", b"\xB5\xB5", "도"),
            ("ANSI_950", b"\xB9\xCF", "圖"),
            ("8859_1", b"\xE9", "é"),
            ("ISO8859-1", b"\xE9", "é"),
            ("MAC-ROMAN", b"\x8E", "é"),
            ("DOS850", b"\x82", "é"),
            ("dos437", b"\xF8", "°"),
        ] {
            let (got, _, warnings) = read(&dxf(Some(name), bytes));
            assert_eq!(got, want, "{name}");
            assert!(warnings.is_empty(), "{name}: {warnings:?}");
        }
    }

    /// 指定が無い・知らないときの推測。どちらで読んだかと、化けたかもしれないことを伝える。
    #[test]
    fn undeclared_text_is_guessed_with_a_warning() {
        let cases: [(&[u8], &str); 20] = [
            // 日本語。
            (b"\x95\xC7", "壁"),
            (b"\x8E\xC0\x90\xFC", "実線"),
            (b"\xBA\xDD\xB8\xD8\xB0\xC4", "ｺﾝｸﾘｰﾄ"),
            // 半角カナのところは UTF-8 としても正しい。
            (b"\xDA\xB2\xD4\xB0\xDA\xB2\xD4\xB0\x95\xC7", "ﾚｲﾔｰﾚｲﾔｰ壁"),
            // 長さの上限で切られて、最後の 1 文字だけ壊れた名前（決め手の字がじゅうぶんある）。
            (
                b"\x82\xA0\x82\xA0\x82\xA0\x82\xA0\x82\xA0\x82\xA0\x82\xA0\x82\xA0\x82\xA0\x82\xA0\x82\xA0\x95",
                "あああああああああああ�95",
            ),
            (b"\x83\x68\x83\x41", "ドア"),
            // 2 バイト目が ASCII の 1 文字だけ。Windows-1252 に無いバイトがある。
            (b"\x90\x7D", "図"),
            (b"2\x81\x7E3", "2×3"),
            (b"1F\x81\x602F", "1F～2F"),
            (b"\x81\x7C", "－"),
            // 西欧。シフト JIS としても矛盾なく読めてしまうもの。
            (b"45\xB0", "45°"),
            (b"\xD845,6", "Ø45,6"),
            (b"Stra\xDFe", "Straße"),
            (b"\xC4\xDC\xD6", "ÄÜÖ"),
            (b"SE\xC7\xC3O", "SEÇÃO"),
            (b"Pr\xE9sentation", "Présentation"),
            (b"don\x92t", "don’t"),
            (b"A\x96B", "A–B"),
            (b"L\x92\xE9tage cr\xE9\xE9 \xE0 45\xB0", "L’étage créé à 45°"),
            // Windows-1252 に無いバイト。
            (b"a\x81b\x8D", "a�81b�8D"),
        ];
        for declared in [None, Some("ANSI_9999"), Some("UNDEFINED"), Some("")] {
            for (bytes, want) in cases {
                let (got, encoding, warnings) = read(&dxf(declared, bytes));
                assert_eq!(got, want, "{declared:?}");
                assert!(warnings[0].contains(encoding), "{warnings:?}");
                assert!(warnings[0].contains("化けている"), "{warnings:?}");
                if let Some(name) = declared.filter(|n| !n.is_empty()) {
                    assert!(warnings[0].contains(name), "{warnings:?}");
                }
            }
        }
    }

    /// 指定が中身に合わないとき。西欧を名乗る日本語だけ読み替え、ほかは指定を信じる。
    #[test]
    fn a_code_page_that_does_not_fit() {
        // 「高さ」の 0x8D は Windows-1252 に無い。
        let (name, _, warnings) = read(&dxf(Some("ANSI_1252"), b"\x8D\x82\x82\xB3"));
        assert_eq!(name, "高さ");
        assert!(warnings[0].contains("ANSI_1252"), "{warnings:?}");

        // 2 バイトの文字コードで少し壊れているだけなら、指定のまま読む（中国語・韓国語の字は、
        // シフト JIS としては半角カナの並びに見える）。
        let walls = b"\xC3\xC5\xB4\xB0\xC7\xBD\xCC\xE5\x88";
        let (name, encoding, warnings) = read(&dxf(Some("ANSI_936"), walls));
        assert_eq!((name.as_str(), encoding), ("门窗墙体�88", PAGES[1].0));
        assert_eq!(warnings.len(), 1, "推測の警告は出さない: {warnings:?}");
        assert!(warnings[0].contains("1 個"), "{warnings:?}");
    }

    /// 同じレイヤ名が図形の数だけ繰り返される図面。`ﾚｲﾔｰ`・`ﾌｪﾝｽ`・`墙`・`창호` は、たまたま UTF-8 としても
    /// 正しいので、延べ数で数えると UTF-8 に見えて、残りの名前が化ける。
    #[test]
    fn a_name_repeated_on_many_shapes_is_counted_once() {
        type Name = (&'static [u8], &'static str, usize);
        const LAYER: Name = (b"\xDA\xB2\xD4\xB01", "ﾚｲﾔｰ1", 200);
        const FENCE: Name = (b"\xCC\xAA\xDD\xBD", "ﾌｪﾝｽ", 200);
        const DEGREE: Name = (b"45\xDF", "45ﾟ", 200);
        const DIMENSION: Name = (b"\x90\xA1\x96\x40", "寸法", 5);
        const WALL: Name = (b"\x95\xC7", "壁", 5);
        // 長さの上限で、「外形」の途中で切られた名前。
        const CUT: Name = (b"\x8A\x4F\x8C", "外�8C", 5);
        const ZH_WALL: Name = (b"\xC7\xBD", "墙", 400);
        const ZH_DOOR: Name = (b"\xC3\xC5", "门", 5);
        const ZH_WINDOW: Name = (b"\xB4\xB0", "窗", 5);
        const KO_WINDOWS: Name = (b"\xC3\xA2\xC8\xA3", "창호", 400);
        const KO_WINDOW: Name = (b"\xC3\xA2", "창", 5);
        const KO_WALL: Name = (b"\xBA\xAE", "벽", 5);
        const KO_SECTION: Name = (b"\xB4\xDC\xB8\xE9\xB5\xB5", "단면도", 5);
        let cases: [(Option<&str>, &[Name]); 10] = [
            (Some("ANSI_932"), &[LAYER, DIMENSION]),
            (Some("ANSI_932"), &[FENCE, WALL]),
            (Some("ANSI_932"), &[LAYER, DIMENSION, CUT]),
            (Some("ANSI_936"), &[ZH_WALL, ZH_DOOR, ZH_WINDOW]),
            (Some("ANSI_949"), &[KO_WINDOWS, KO_WALL]),
            // 違う名前だけを数えても、UTF-8 として正しいほうが多い。
            (Some("ANSI_949"), &[KO_WINDOWS, KO_WINDOW, KO_SECTION]),
            (Some("ANSI_1252"), &[LAYER, DIMENSION]),
            (None, &[LAYER, DIMENSION]),
            (None, &[LAYER, FENCE, WALL]),
            (None, &[DEGREE, DIMENSION]),
        ];
        for (declared, names) in cases {
            let drawing = |bytes: fn(&Name) -> &'static [u8]| {
                let line = |name: &Name| [bytes(name), b"\r\n"].concat().repeat(name.2);
                let lines: Vec<u8> = names.iter().flat_map(line).collect();
                [dxf(declared, b""), lines].concat()
            };
            let want = String::from_utf8(drawing(|name| name.1.as_bytes())).unwrap();
            assert_eq!(decode(&drawing(|name| name.0)).text, want, "{declared:?}");
        }
    }

    /// 読めない字だけが違う 2 つの名前は、違う名前のまま残る（別のレイヤが 1 つにまとまらない）。
    #[test]
    fn unreadable_names_stay_distinct() {
        let read_name = |bytes: &[u8]| read(&dxf(Some("ANSI_1252"), bytes)).0;
        assert_ne!(read_name(b"\x81"), read_name(b"\x8D"));
    }

    /// 一部だけ壊れた UTF-8 と、文字の途中で切れた UTF-8 は、ほかの文字コードにしない。
    #[test]
    fn slightly_broken_utf8_is_still_utf8() {
        for (declared, text, broken) in [
            ("ANSI_932", "鉄筋コンクリート壁の仕上げ", &b"\xE5\xA3"[..]),
            // 名乗っている文字コードでも、たまたま全部読めてしまう（`謨ｷ蝨ｰ 謨ｷ蝨ｰ繧ｳ…`）。
            ("ANSI_932", "敷地 敷地コンクリート駐車", b"\xE5"),
            // 1 バイトの文字コードを名乗っていると、その文字コードでも全部読めてしまう。
            ("ANSI_1252", "Außenwände, größere Türen, Übergang", b"\xC3"),
        ] {
            let (name, encoding, warnings) =
                read(&dxf(Some(declared), &[text.as_bytes(), broken].concat()));
            assert!(name.starts_with(&format!("{text}�")), "{name}");
            assert_eq!(encoding, "UTF-8");
            assert_eq!(
                warnings,
                ["UTF-8 として読めない文字が 1 個あり、「�」とバイトの番号に置き換えました"]
            );
        }

        let cut = &dxf(Some("ANSI_932"), "壁".as_bytes());
        let (name, encoding, _) = read(&cut[..cut.len() - 3]);
        assert_eq!((name.as_str(), encoding), ("�E5A3", "UTF-8"));
    }

    /// 2 バイト文字の 1 バイト目だけが残っていても、後ろの ASCII の文字と改行を食べない。
    #[test]
    fn a_lone_lead_byte_does_not_swallow_what_follows() {
        let (name, _, _) = read(&dxf(Some("ANSI_932"), b"\x82@\x95\xC7"));
        assert_eq!(name, "�82@壁");
        for declared in ["ANSI_932", "ANSI_936", "ANSI_949", "ANSI_950"] {
            let bytes = [&dxf(Some(declared), b"\x88")[..], b"  0\r\nEOF\r\n"].concat();
            let text = decode(&bytes).text.into_owned();
            assert!(text.ends_with("�88\r\n  0\r\nEOF\r\n"), "{text:?}");
        }
    }

    #[test]
    fn escapes_in_names() {
        for (name, want) in [
            ("Planungsb\\U+00fcro", "Planungsbüro"),
            ("能\\U+5E73\\U+9762", "能平面"),
            ("\\U+D842\\U+DFB7", "𠮷"),
            ("\\M+182A0\\M+18365", "あテ"),
            ("\\M+2B9CF \\M+3B5B5 \\M+5B2E3", "圖 도 层"),
            // 形の違うもの・文字にならないもの・制御文字は、そのまま。
            ("C:\\Users\\x", "C:\\Users\\x"),
            ("\\U+12", "\\U+12"),
            ("\\U++123", "\\U++123"),
            ("\\U+D842", "\\U+D842"),
            ("\\U+D842\\U+0041", "\\U+D842A"),
            ("\\U+000A", "\\U+000A"),
            ("\\M+182", "\\M+182"),
            ("\\M+10041", "\\M+10041"),
            ("\\M+48861", "\\M+48861"),
            ("\\U+壁", "\\U+壁"),
            ("90%%d", "90%%d"),
        ] {
            assert_eq!(unescape(name), want, "{name}");
        }
    }

    /// 改行が `\r` だけの、昔の Mac の形でも指定を見つける。
    #[test]
    fn code_page_is_found_with_mac_line_ends() {
        let bytes: Vec<u8> = dxf(Some("MAC-ROMAN"), b"\x8E")
            .into_iter()
            .filter(|&b| b != b'\n')
            .collect();
        assert_eq!(decode(&bytes).encoding, "Mac Roman");
    }
}
