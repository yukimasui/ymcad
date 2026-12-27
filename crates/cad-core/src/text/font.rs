//! 内蔵の線フォント「ymcad Stroke」。
//!
//! 1 文字は何本かの折れ線（中心線）でできている。太さは持たないので、描く側が線の太さを決める。
//! 塗りつぶしの字形（■ ● など）も、輪郭と内側の細かい横線で塗って見えるようにしてある。
//!
//! 座標は**文字の高さ（大文字の高さ）= 1**。ベースラインが `y = 0`、字送りの左端が `x = 0`、
//! `y` は上向き。漢字とかなは、だいたい `-0.1` から `1.2` の高さに収まる。
//!
//! データは Noto Sans CJK JP の Thin から作った（SIL OFL 1.1。[`LICENSE`]）。形式と由来は
//! `assets/strokefont/README.md`、作り方は `tools/strokefont/README.md` に書いてある。

use crate::geom::{Line, Point2};
use std::cmp::Ordering;
use std::fmt;
use std::sync::OnceLock;

/// フォントのデータのライセンス（SIL Open Font License 1.1）の全文。
///
/// データは実行ファイルに埋め込まれるので、配布物からこの文と [`COPYRIGHT`] が読めるようにしておくこと。
pub const LICENSE: &str = include_str!("../../assets/strokefont/OFL.txt");

/// フォントのデータの由来と、元のフォントの著作権表示。
pub const COPYRIGHT: &str = include_str!("../../assets/strokefont/COPYRIGHT.txt");

/// データの上での、大文字の高さ。座標はこの目盛の整数で入っている。
const CAP_HEIGHT: u16 = 84;

/// 埋め込んだフォント。頭の部分が読めないデータなら、コンパイルが止まる。
static BUILTIN: Font = match Font::parse(include_bytes!("../../assets/strokefont/ymcad-stroke.bin"))
{
    Some(font) => font,
    None => panic!("ymcad-stroke.bin を読めません"),
};

/// 無い文字の代わりに出す四角（豆腐）。全角の幅で、「□」と見分けられるように縦長にしてある。
const TOFU: Glyph = Glyph {
    advance: 115,
    strokes: &[5, 22, 0, 93, 0, 93, 92, 22, 92, 22, 0, 0],
};

/// 見えず、幅も無い文字。
const NOTHING: Glyph = Glyph {
    advance: 0,
    strokes: &[],
};

/// 文字 `c` の字形を返す。
///
/// フォントに無い文字は豆腐（四角）になる（[`has_glyph`] で分かる）。
/// 改行などの制御文字と、異体字セレクタのように見えない文字は、線も字送りも無い。
#[must_use]
pub fn glyph(c: char) -> Glyph {
    if is_invisible(c) {
        return NOTHING;
    }
    BUILTIN.find(c).unwrap_or(TOFU)
}

/// [`coarse_glyph`] の線が、[`glyph`] の線からずれてよい幅。大文字の高さに対する倍率。
pub(super) const COARSE_SAG: f64 = 0.04;

/// 点を間引いた字形。小さく描くと [`glyph`] と見分けが付かず、点は 6 割ほどで済む。
///
/// 初めて呼んだときに、全部の字をまとめて間引く。
pub(super) fn coarse_glyph(c: char) -> Glyph {
    if is_invisible(c) {
        return NOTHING;
    }
    coarse().find(c).unwrap_or(TOFU)
}

/// 間引いた字形。初めて呼んだときに作る（リリースビルドで 25〜50 ミリ秒）。
fn coarse() -> Font {
    static COARSE: OnceLock<(Vec<u8>, Vec<u8>)> = OnceLock::new();
    let (index, data) = COARSE.get_or_init(|| BUILTIN.thinned(COARSE_SAG));
    Font { index, data }
}

/// 小さく描くときの字形を、先に作っておく。
///
/// 作らなくても、初めて要るときに作られる。その 1 回だけ画面が引っ掛かるので、画面のあるアプリは、起動の後に
/// 別のスレッドで呼んでおく。
pub fn prepare_small_glyphs() {
    coarse();
}

/// 文字 `c` を豆腐にせずに出せるか。
#[must_use]
pub fn has_glyph(c: char) -> bool {
    is_invisible(c) || BUILTIN.find(c).is_some()
}

/// 見えない文字。文字列に混ざっていても、豆腐にせず、幅も取らない。
///
/// - 異体字セレクタ（`U+FE00` 台・`U+E0100` 台）は、人名や地名の漢字に付いてくることがある
/// - `U+00AD` は「ここで行を分けてよい」という印。元のフォントには「-」の形があるが、貼り付けた
///   文字列に混ざっていると、どこにも無いはずの「-」が出てしまう
fn is_invisible(c: char) -> bool {
    c.is_control()
        || matches!(c,
            '\u{AD}'
            | '\u{200B}'..='\u{200F}'
            | '\u{2028}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{FE00}'..='\u{FE0F}'
            | '\u{FEFF}'
            | '\u{E0100}'..='\u{E01EF}')
}

/// 1 文字の形。
#[derive(Clone, Copy)]
pub struct Glyph {
    advance: u8,
    /// 線のデータ。長さを持たず、点の数が 0 の所で終わる（切れ端はフォントの末尾まで続いている）。
    strokes: &'static [u8],
}

impl Glyph {
    /// 字送り。次の文字の左端までの長さ。
    #[must_use]
    pub fn advance(&self) -> f64 {
        f64::from(self.advance) / f64::from(CAP_HEIGHT)
    }

    /// 線を順に返す。空白なら 1 本も無い。
    pub fn strokes(&self) -> impl Iterator<Item = Stroke> + Clone {
        let mut rest = self.strokes;
        std::iter::from_fn(move || {
            let (&count, tail) = rest.split_first()?;
            // 0 は字形の終わり。データが途中で切れているときも、そこで終わりにする。
            let (xy, tail) = tail
                .split_at_checked(2 * usize::from(count))
                .filter(|_| count > 0)?;
            rest = tail;
            Some(Stroke { xy })
        })
    }
}

impl fmt::Debug for Glyph {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Glyph")
            .field("advance", &self.advance())
            .field("strokes", &self.strokes().collect::<Vec<_>>())
            .finish()
    }
}

/// 1 本の折れ線。
#[derive(Clone, Copy)]
pub struct Stroke {
    xy: &'static [u8],
}

impl Stroke {
    /// 折れ線の点を順に返す。
    pub fn points(&self) -> impl DoubleEndedIterator<Item = Point2> + ExactSizeIterator + Clone {
        let at = |v: u8| f64::from(i8::from_le_bytes([v])) / f64::from(CAP_HEIGHT);
        let (points, _) = self.xy.as_chunks::<2>();
        points.iter().map(move |&[x, y]| Point2::new(at(x), at(y)))
    }
}

impl fmt::Debug for Stroke {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.points()).finish()
    }
}

/// フォントのデータを、索引と字形に分けたもの。
#[derive(Clone, Copy)]
struct Font {
    index: &'static [u8],
    data: &'static [u8],
}

impl Font {
    /// 索引 1 件のバイト数（文字 u32 + 字形の位置 u32）。
    const ENTRY: usize = 8;

    /// 頭の部分を確かめる。知らない形式なら `None`。
    const fn parse(bytes: &'static [u8]) -> Option<Self> {
        let Some((b"YMSTROKE", bytes)) = bytes.split_first_chunk() else {
            return None;
        };
        let Some((version, bytes)) = bytes.split_first_chunk() else {
            return None;
        };
        let Some((cap_height, bytes)) = bytes.split_first_chunk() else {
            return None;
        };
        let Some((count, bytes)) = bytes.split_first_chunk() else {
            return None;
        };
        if u16::from_le_bytes(*version) != 1 || u16::from_le_bytes(*cap_height) != CAP_HEIGHT {
            return None;
        }
        let Some(size) = (u32::from_le_bytes(*count) as usize).checked_mul(Self::ENTRY) else {
            return None;
        };
        let Some((index, data)) = bytes.split_at_checked(size) else {
            return None;
        };
        Some(Self { index, data })
    }

    /// 字形の数。
    fn len(&self) -> usize {
        self.index.len() / Self::ENTRY
    }

    /// 索引の `i` 番目の（文字, 字形の位置）。
    fn entry(&self, i: usize) -> Option<(u32, usize)> {
        let (code, rest) = self.index.get(i * Self::ENTRY..)?.split_first_chunk()?;
        let offset = u32::from_le_bytes(*rest.first_chunk()?);
        Some((u32::from_le_bytes(*code), usize::try_from(offset).ok()?))
    }

    /// 線が `sag`（大文字の高さに対する倍率）より動かない点を除いた、索引とデータ。
    fn thinned(&self, sag: f64) -> (Vec<u8>, Vec<u8>) {
        let (mut index, mut data) = (Vec::with_capacity(self.index.len()), Vec::new());
        for (code, offset) in (0..self.len()).filter_map(|i| self.entry(i)) {
            let Some((&advance, strokes)) = self.data.get(offset..).and_then(<[u8]>::split_first)
            else {
                continue;
            };
            let Ok(offset) = u32::try_from(data.len()) else {
                break;
            };
            index.extend_from_slice(&code.to_le_bytes());
            index.extend_from_slice(&offset.to_le_bytes());
            data.push(advance);
            for stroke in (Glyph { advance, strokes }).strokes() {
                let count_at = data.len();
                data.push(1);
                data.extend_from_slice(&stroke.xy[..2]);
                let points: Vec<Point2> = stroke.points().collect();
                thin_out(&points, 0, sag, &mut |i| {
                    data[count_at] += 1;
                    data.extend_from_slice(&stroke.xy[2 * i..2 * i + 2]);
                });
            }
            data.push(0);
        }
        (index, data)
    }

    fn find(&self, c: char) -> Option<Glyph> {
        let (mut lo, mut hi) = (0, self.len());
        while lo < hi {
            let mid = lo.midpoint(hi);
            let (code, offset) = self.entry(mid)?;
            match code.cmp(&u32::from(c)) {
                Ordering::Less => lo = mid + 1,
                Ordering::Greater => hi = mid,
                Ordering::Equal => {
                    let (&advance, strokes) = self.data.get(offset..)?.split_first()?;
                    return Some(Glyph { advance, strokes });
                }
            }
        }
        None
    }
}

/// 折れ線 `points` のうち、省くと線が `sag` より動く点の番号と、最後の点の番号を、順に `keep` へ渡す。
/// 番号は `points` の最初の点を `first` とする。
fn thin_out(points: &[Point2], first: usize, sag: f64, keep: &mut impl FnMut(usize)) {
    let last = points.len() - 1;
    let straight = Line::new(points[0], points[last]);
    let farthest = (1..last)
        .map(|i| (i, straight.dist_to(points[i])))
        .max_by(|a, b| a.1.total_cmp(&b.1));
    match farthest {
        Some((i, dist)) if dist > sag => {
            thin_out(&points[..=i], first, sag, keep);
            thin_out(&points[i..], first + i, sag, keep);
        }
        _ => keep(first + last),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::tolerance::eq_len;

    /// 図面でよく使う記号。
    const DRAFTING: &str = "①②③④⑤⑥⑦⑧⑨⑩⑪⑫⑬⑭⑮⑯⑰⑱⑲⑳㎡㎥㎜㎝㎞㎏㏄㎎㈱㈲№℡ⅠⅡⅢⅣⅤⅥⅦⅧⅨⅩⅪⅫ\
        ⅰⅱⅲⅳⅴφΦØ⌀°℃±×÷√∠⊥∥⌒≒≠≦≧≡∞~～〜−－ーµμΩ□■○●◎△▲▽▼◇◆☆★→←↑↓↔⇒⇔※〒☎々〆ヶ・…\
        ⏤⏥⌭⌓⌖⌯⌰⌴⌵↧⌲⌳⟂⫽℄‐–—′″¥￥〔〕【】「」『』✓Ⓐ❶⓫㊤㊥㊦㍉㍍㌔²³⁴⁵⁶⁻₀₁₂𠮷髙﨑";

    /// よその国の図面で使う文字。
    const FOREIGN: &str = "ÀÉÎÕÜßæçøÅ ĄćČďĘĞğĢİıĶłŃňŐőŘşŠţťŮűŻžŒ ĂẠếộửỹ ΔΩάύ ЁйфщЄіїҐґ";

    fn points(c: char) -> Vec<Vec<Point2>> {
        glyph(c).strokes().map(|s| s.points().collect()).collect()
    }

    /// どの文字も、豆腐でなく、線がある。
    fn assert_no_missing(chars: &[char]) {
        let missing: Vec<char> = chars
            .iter()
            .copied()
            .filter(|&c| !has_glyph(c) || glyph(c).strokes().next().is_none())
            .collect();
        let some: String = missing.iter().take(20).collect();
        assert!(missing.is_empty(), "{} 字ありません: {some}", missing.len());
    }

    /// (縦の線分の数, 横の線分の数, 斜めの線分の数)
    fn directions(c: char) -> (usize, usize, usize) {
        let mut n = (0, 0, 0);
        for s in points(c) {
            for w in s.windows(2) {
                match (eq_len(w[0].x, w[1].x), eq_len(w[0].y, w[1].y)) {
                    (true, _) => n.0 += 1,
                    (_, true) => n.1 += 1,
                    _ => n.2 += 1,
                }
            }
        }
        n
    }

    /// 線の下端と上端。
    fn extent(c: char) -> (f64, f64) {
        points(c)
            .iter()
            .flatten()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| {
                (lo.min(p.y), hi.max(p.y))
            })
    }

    #[test]
    fn index_is_sorted_and_every_glyph_ends_exactly_where_the_next_begins() {
        let count = BUILTIN.len();
        assert!(count > 20_000, "字形が少なすぎます: {count}");
        let mut last = None;
        let mut end = 0;
        for i in 0..count {
            let (code, offset) = BUILTIN.entry(i).expect("索引を読める");
            assert!(last < Some(code), "U+{code:04X} の並びが昇順ではありません");
            last = Some(code);
            assert_eq!(
                offset, end,
                "U+{code:04X} の位置が前の字形の終わりと違います"
            );
            // 線を最後まで読む。1 本は 2 点以上で、0 で終わる。
            let mut at = offset + 1;
            loop {
                let n = usize::from(BUILTIN.data[at]);
                at += 1;
                if n == 0 {
                    break;
                }
                assert!(n >= 2, "U+{code:04X} に 1 点だけの線があります");
                at += n * 2;
            }
            end = at;
            let c = char::from_u32(code).expect("文字のコード");
            assert_eq!(
                BUILTIN
                    .find(c)
                    .expect("索引から引ける")
                    .strokes()
                    .map(|s| s.points().len() * 2 + 1)
                    .sum::<usize>(),
                end - offset - 2,
                "U+{code:04X} を最後まで読めていません"
            );
        }
        // 末尾でぴったり尽きる。
        assert_eq!(end, BUILTIN.data.len());
    }

    /// 間引いた字形は、どの字も、線の数と両端が同じで、線がほとんど動かない。短い折れは残る。
    #[test]
    fn coarse_glyphs_keep_their_shape() {
        let (mut all, mut left) = (0, 0);
        for i in 0..BUILTIN.len() {
            let (code, _) = BUILTIN.entry(i).expect("索引を読める");
            let c = char::from_u32(code).expect("文字のコード");
            let coarse = coarse_glyph(c);
            assert_eq!(coarse.advance, glyph(c).advance);
            assert_eq!(coarse.strokes().count(), glyph(c).strokes().count());
            for (thin, stroke) in coarse.strokes().zip(glyph(c).strokes()) {
                let points: Vec<Point2> = stroke.points().collect();
                let kept: Vec<Point2> = thin.points().collect();
                assert_eq!((kept.first(), kept.last()), (points.first(), points.last()));
                for p in &points {
                    let lines = kept.windows(2).map(|w| Line::new(w[0], w[1]).dist_to(*p));
                    let off = lines.fold(f64::INFINITY, f64::min);
                    assert!(off <= COARSE_SAG, "「{c}」が {off} ずれます");
                }
                all += points.len();
                left += kept.len();
            }
        }
        assert!(3 * left < 2 * all, "点が減っていません: {all} → {left}");
        // 「1」の先の折れが無いと、斜めの線に見える。
        let one = coarse_glyph('1').strokes().map(|s| s.points().len());
        assert!(one.max() >= Some(3));
    }

    #[test]
    fn every_jis_x_0208_character_has_strokes() {
        // 生成スクリプトが書いた区点表。1 行が 1 区（94 点）で、空いている点は全角の空白。
        let table = include_str!("../../assets/strokefont/jisx0208.txt");
        assert!(table.lines().all(|row| row.chars().count() == 94));
        assert_eq!(table.lines().count(), 84);
        let chars: Vec<char> = table
            .chars()
            .filter(|c| !c.is_control() && *c != '\u{3000}')
            .collect();
        assert_eq!(chars.len(), 6_878);
        assert_no_missing(&chars);
    }

    #[test]
    fn drafting_symbols_and_foreign_letters_are_not_tofu() {
        assert_no_missing(&DRAFTING.chars().collect::<Vec<_>>());
        assert_no_missing(&FOREIGN.replace(' ', "").chars().collect::<Vec<_>>());
    }

    #[test]
    fn unknown_characters_become_a_box() {
        for c in ['\u{AC00}', '\u{1F600}', '\u{E000}'] {
            assert!(!has_glyph(c));
            let g = glyph(c);
            assert!(eq_len(g.advance(), glyph('一').advance()));
            let box_ = points(c);
            assert_eq!(box_.len(), 1);
            assert_eq!(box_[0].len(), 5);
            assert!(box_[0][0].eq_tol(box_[0][4]));
            assert_eq!(directions(c), (2, 2, 0));
        }
    }

    #[test]
    fn blanks_only_advance_and_invisible_characters_do_nothing() {
        for c in [' ', '\u{A0}', '\u{2007}', '\u{2009}', '\u{3000}'] {
            assert!(has_glyph(c));
            assert!(glyph(c).advance() > 0.2);
            assert_eq!(glyph(c).strokes().count(), 0);
        }
        assert!(eq_len(glyph('\u{3000}').advance(), glyph('一').advance()));
        // 人名・地名の漢字に付く異体字セレクタ（U+E0100）や、貼り付けで混ざるゼロ幅の空白も含む。
        for c in "\0\t\n\r\u{7F}\u{85}\u{AD}\u{200B}\u{FEFF}\u{FE0F}\u{E0100}".chars() {
            assert!(has_glyph(c));
            assert!(eq_len(glyph(c).advance(), 0.0));
            assert_eq!(glyph(c).strokes().count(), 0);
        }
    }

    #[test]
    fn full_width_characters_share_one_advance() {
        // 1000 / 733 を 1/84 の目盛に丸めた値。
        let full = 115.0 / 84.0;
        let table = include_str!("../../assets/strokefont/jisx0208.txt");
        let kanji = table.lines().skip(15).flat_map(str::chars);
        let others = "あんアンー、。「」・①⑳㎡㈱℡Ａ１％■●→　";
        for c in kanji.chain(others.chars()) {
            assert!(
                eq_len(glyph(c).advance(), full),
                "{c}: {}",
                glyph(c).advance()
            );
        }
        assert!(glyph('i').advance() < glyph('m').advance());
        // 数字は桁がそろう。
        for c in '0'..='9' {
            assert!(eq_len(glyph(c).advance(), glyph('0').advance()));
        }
    }

    #[test]
    fn straight_letters_have_only_horizontal_and_vertical_lines() {
        for c in "一二三工土王口日田目亜HEFTLI+-=□┼ニエロコー".chars() {
            let (vertical, horizontal, slanted) = directions(c);
            assert!(vertical + horizontal > 0, "{c} に線がありません");
            assert_eq!(slanted, 0, "{c} に斜めの線があります: {:?}", points(c));
        }
        assert_eq!(directions('一'), (0, 1, 0));
        assert_eq!(directions('三'), (0, 3, 0));
        assert_eq!(directions('H'), (2, 1, 0));
        assert_eq!(directions('T'), (1, 1, 0));
    }

    #[test]
    fn latin_letters_line_up_on_the_baseline_and_the_cap_height() {
        for c in "HEFTLIZAVXMNOCGSDBPRUJK0123456789".chars() {
            let (lo, hi) = extent(c);
            assert!(eq_len(lo, 0.0), "{c} の下端: {lo}");
            assert!(eq_len(hi, 1.0), "{c} の上端: {hi}");
        }
        let x_height = extent('x').1;
        for c in "acemnorsuvwxz".chars() {
            assert!(eq_len(extent(c).0, 0.0), "{c}");
            assert!(eq_len(extent(c).1, x_height), "{c}");
        }
    }

    #[test]
    fn solid_symbols_are_filled_with_lines() {
        // 「■」は「□」と同じ外側の線を持ち、その中が 1 目盛おきの横線で埋まっている。
        for (solid, hollow) in [('■', '□'), ('●', '○'), ('▲', '△'), ('▼', '▽'), ('◆', '◇')]
        {
            let (a, b) = (extent(solid), extent(hollow));
            assert!(
                (a.0 - b.0).abs() < 0.03 && (a.1 - b.1).abs() < 0.03,
                "{solid}{hollow}"
            );
            assert!(directions(solid).1 > directions(hollow).1 + 60, "{solid}");
        }
        // 小数点は、輪が中まで詰まっている。
        assert!(points('.').len() >= 3);
    }

    #[test]
    fn broken_data_never_panics() {
        // 「A」と「B」だけの小さなフォント。
        let mut good = b"YMSTROKE".to_vec();
        good.extend([1, 0, 84, 0, 2, 0, 0, 0]);
        good.extend([65, 0, 0, 0, 0, 0, 0, 0]);
        good.extend([66, 0, 0, 0, 7, 0, 0, 0]);
        good.extend([50, 2, 0, 0, 10, 84, 0]);
        good.extend([60, 3, 0, 0, 10, 84, 20, 0, 2, 0, 0, 5, 5, 0]);
        // 「A」と「B」の、線ごとの点の数。読めないデータなら空。
        let read = |bytes: &[u8]| -> Vec<Vec<usize>> {
            let font = Font::parse(bytes.to_vec().leak());
            "AB".chars()
                .filter_map(|c| font?.find(c))
                .map(|g| g.strokes().map(|s| s.points().count()).collect())
                .collect()
        };
        assert_eq!(read(&good), [vec![2], vec![3, 2]]);
        // 途中で切れていても、読めた所までで止まる。
        assert_eq!(read(&good[..good.len() - 4]), [vec![2], vec![3]]);
        assert_eq!(read(&good[..20]).len(), 0);
        for n in 0..good.len() {
            let _ = read(&good[..n]);
        }
        // どの 1 バイトが化けていても、落ちない。
        for i in 0..good.len() {
            for v in [0, 1, 127, 255] {
                let mut bad = good.clone();
                bad[i] = v;
                let _ = read(&bad);
            }
        }
    }

    #[test]
    fn debug_output_shows_only_that_glyph() {
        // 線のデータはフォントの末尾まで続く切れ端なので、そのまま出すと数 MB になる。
        let shown = format!("{:?}", glyph('一'));
        assert!(shown.starts_with("Glyph { advance: 1.36"), "{shown}");
        assert!(shown.len() < 200, "{} バイト", shown.len());
    }

    #[test]
    fn license_and_copyright_can_be_shown() {
        assert!(LICENSE.contains("SIL OPEN FONT LICENSE Version 1.1"));
        assert!(COPYRIGHT.contains("© 2014-2021 Adobe"));
        assert!(COPYRIGHT.contains("Reserved Font Name 'Source'"));
    }
}
