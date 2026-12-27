//! DXF に書く、レイヤとブロックの名前と、文字の中身。

use std::collections::HashMap;

use super::blocks::Blocks;
use super::text;
use crate::document::Document;
use crate::dxf::encoding::{unescape, CodePage};
use crate::dxf::{is_layout_block, sanitize_layer_name};
use crate::layer::LayerId;

/// DXF に書く名前と、それを書く文字コード（ADR-0076）。
///
/// **次の順に決める。** 入れ替えると、名前が重なったり、読み戻したときに別の名前になったりする。
///
/// 1. R12 の名前に使えない字を直す（[`sanitize_layer_name`]）。値を変えた形の `BLOCK` は、値を足した名前
///    （`扉_幅300`）で始める（[`Blocks`]）
/// 2. 全部の名前と文字の中身を見て、ファイルの文字コードを決める（[`CodePage::for_names`]）
/// 3. その文字コードで書ける字にする（[`CodePage::fit`]）
/// 4. 用紙を指すブロックの名前（`$PAPER_SPACE` など）は、頭に `_` を付ける。そのまま書くと、読む側が部品と
///    みなさず、置いたものごと消える
/// 5. 同じになった名前に `_2`, `_3`, … を付ける（[`Used`]）
pub(super) struct Names {
    /// ファイルの文字コード。名前も文字の中身も ASCII だけなら `None`。
    pub code_page: Option<CodePage>,
    layers: HashMap<LayerId, String>,
    /// [`Blocks::iter`] の順。
    blocks: Vec<String>,
}

impl Names {
    pub fn new(doc: &Document, blocks: &Blocks<'_>) -> Self {
        let layers = doc.layers().iter().map(|(_, layer)| &layer.name);
        let all = layers.chain(blocks.iter().map(|block| &block.name));
        let clean = all.map(|name| sanitize_layer_name(name));
        let clean: Vec<String> = clean.chain(text::all_rows(doc)).collect();
        let code_page = CodePage::for_names(&clean);
        let fit = |name: &str| {
            let clean = sanitize_layer_name(name);
            match code_page {
                Some(page) => page.fit(&clean),
                None => clean,
            }
        };

        let mut used = Used::default();
        let layers = doc.layers().iter();
        let layers = layers.map(|(id, layer)| (id, used.unique(fit(&layer.name))));
        let layers = layers.collect();

        // 定義の名前を先に取る。`扉_幅300` という名前の定義がほかにあれば、値を変えた形のほうに番号が付く。
        let mut used = Used::default();
        let block_name = |name: &str| {
            let name = fit(name);
            if is_layout_block(&unescape(&name)) {
                format!("_{name}")
            } else {
                name
            }
        };
        let mut names = vec![String::new(); blocks.iter().len()];
        for variants in [false, true] {
            for (name, block) in names.iter_mut().zip(blocks.iter()) {
                if block.is_variant == variants {
                    *name = used.unique(block_name(&block.name));
                }
            }
        }
        Self {
            code_page,
            layers,
            blocks: names,
        }
    }

    pub fn layer(&self, id: LayerId) -> &str {
        self.layers.get(&id).map_or("0", String::as_str)
    }

    /// 文字の 1 行の中身。
    pub fn text(&self, row: &str) -> String {
        let row = text::escaped(row);
        match self.code_page {
            Some(page) => page.fit(&row),
            None => row,
        }
    }

    /// [`Blocks::iter`] の `index` 番目の名前。
    pub fn block(&self, index: usize) -> &str {
        &self.blocks[index]
    }
}

/// 使った名前。
///
/// 大文字と小文字だけが違う名前も、重なりとみなす。ほかの CAD は区別せず、ymcad もブロックの名前は
/// 大文字にそろえて引くので、`ａ` と `Ａ` を両方書くと、開いたときに 1 つにまとまってしまう。
#[derive(Default)]
struct Used {
    /// 名前（[`Self::key`]）→ 同じ名前がまた来たときに、次に試す番号。
    next: HashMap<String, u32>,
}

impl Used {
    /// 同じ名前かを比べる形。読む側が引くときと同じく、`\U+XXXX` を字に戻してから大文字にそろえる
    /// （書いた字のままでは、`ø` と `Ø` が `\U+00F8` と `\U+00D8` で、別の名前に見える）。
    fn key(name: &str) -> String {
        unescape(name).to_uppercase()
    }

    /// 重ならない名前にする。使ってある名前なら `_2`, `_3`, … を付ける。
    fn unique(&mut self, name: String) -> String {
        let key = Self::key(&name);
        let Some(&(mut number)) = self.next.get(&key) else {
            self.next.insert(key, 2);
            return name;
        };
        loop {
            let candidate = format!("{name}_{number}");
            number += 1;
            let candidate_key = Self::key(&candidate);
            if !self.next.contains_key(&candidate_key) {
                self.next.insert(candidate_key, 2);
                self.next.insert(key, number);
                return candidate;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{AddLayer, DefineComponent};
    use crate::dxf::encoding::cp932_chars;
    use crate::dxf::{read, write};
    use crate::geom::Point2;
    use crate::layer::AciColor;

    const SHIFT_JIS: &str = "シフト JIS（cp932）";

    /// `names` を名前に持つレイヤと、`blocks` を名前に持つコンポーネントのある図面。
    fn drawing<S: AsRef<str>>(names: &[S], blocks: &[S]) -> Document {
        let mut doc = Document::new();
        for name in names {
            doc.apply(Box::new(AddLayer::new(name.as_ref(), AciColor(1))))
                .unwrap();
        }
        for name in blocks {
            let define = DefineComponent::new("C", name.as_ref(), Point2::ORIGIN, Vec::new());
            doc.apply(Box::new(define)).unwrap();
        }
        doc
    }

    /// ファイルに書くバイト列を読み戻した、レイヤ（`0` を除く）とコンポーネントの名前と、文字コード。
    fn read_back(doc: &Document) -> (Vec<String>, Vec<String>, &'static str) {
        let bytes = write::write_to_string(doc).bytes().into_owned();
        let (report, encoding) = read::read_from_bytes(&bytes).unwrap();
        assert_eq!(report.warnings, Vec::<String>::new());
        let doc = report.document;
        let layers = doc.layers().iter().skip(1).map(|(_, l)| l.name.clone());
        let blocks = doc.definitions().iter().map(|(_, d)| d.name.clone());
        (layers.collect(), blocks.collect(), encoding)
    }

    /// 名前 1 つだけの図面で読み戻した名前と、文字コード。
    fn one(name: &str) -> (String, &'static str) {
        let (layers, blocks, encoding) = read_back(&drawing(&[name], &[name]));
        assert_eq!(layers, blocks);
        (layers[0].clone(), encoding)
    }

    /// 日本語の名前は cp932 で書き、`$ACADVER` のすぐ後ろで名乗る。
    #[test]
    fn japanese_names_are_written_in_the_declared_code_page() {
        let bytes = write::write_to_string(&drawing(&["壁"], &["表ソ"]))
            .bytes()
            .into_owned();
        let head = b"999\nymcad \x82\xC5\x8F\x91\x82\xAB\x8F\x6F\x82\xB5\x82\xBD\x90\x7D\x96\xCA\n\
            0\nSECTION\n2\nHEADER\n9\n$ACADVER\n1\nAC1009\n9\n$DWGCODEPAGE\n3\nANSI_932\n9\n$INSBASE\n";
        assert!(bytes.starts_with(head));
        let has = |part: &[u8]| bytes.windows(part.len()).any(|w| w == part);
        assert!(has(b"0\nLAYER\n2\n\x95\xC7\n"));
        assert!(has(b"0\nBLOCK\n8\n0\n2\n\x95\x5C\x83\x5C\n"));
    }

    /// ASCII だけなら、名乗りも注釈も足さない。
    #[test]
    fn ascii_names_need_no_code_page() {
        let report = write::write_to_string(&drawing(&["wall 1"], &["door"]));
        assert!(report
            .text
            .starts_with("0\nSECTION\n2\nHEADER\n9\n$ACADVER\n1\nAC1009\n9\n$INSBASE\n"));
        assert_eq!(report.bytes(), report.text.as_bytes());
    }

    /// cp932 の全部の字が、その 1 字だけの名前でも同じ字に戻る（UTF-8 にも見えるものがある）。
    #[test]
    fn every_cp932_character_comes_back() {
        let chars = cp932_chars();
        assert_eq!(chars.len(), 9274);
        // 全角の空白と、制御文字の U+0080 は `_` になる。
        for c in chars.into_iter().filter(|c| !"\u{3000}\u{80}".contains(*c)) {
            let want = c.to_string();
            assert_eq!(
                one(&want),
                (want.clone(), SHIFT_JIS),
                "U+{:04X}",
                u32::from(c)
            );
        }
    }

    /// 2 字の名前も同じ字に戻る。組み合わせは 8600 万あるので、乱数で選ぶ。
    #[test]
    fn pairs_of_cp932_characters_come_back() {
        let chars = cp932_chars();
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        let mut pick = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            chars[usize::try_from(state % chars.len() as u64).unwrap()]
        };
        for _ in 0..5_000 {
            let name = format!("{}{}", pick(), pick()).replace(['\u{3000}', '\u{80}'], "_");
            assert_eq!(one(&name), (name.clone(), SHIFT_JIS));
        }
    }

    /// cp932 に無い字は、見た目の同じ字か、番号（`\U+XXXX`）で書く。番号は読み戻すと元の字になる。
    #[test]
    fn characters_missing_from_cp932() {
        for (name, written, back) in [
            ("1F〜2F", "1F～2F", "1F～2F"),
            ("壁−1", "壁－1", "壁－1"),
            ("壁‖—‾", "壁∥―￣", "壁∥―￣"),
            ("壁¢£¬¥", "壁￠￡￢￥", "壁￠￡￢￥"),
            ("壁é", "壁\\U+00E9", "壁é"),
            ("한글", "\\U+D55C\\U+AE00", "한글"),
            ("𠮷野", "\\U+D842\\U+DFB7野", "𠮷野"),
            ("😀", "\\U+D83D\\U+DE00", "😀"),
            // 制御文字は番号で書いても字に戻らない。
            ("壁\u{81}", "壁_", "壁_"),
        ] {
            let text = write::write_to_string(&drawing(&[name], &[])).text;
            assert!(
                text.contains(&format!("0\nLAYER\n2\n{written}\n")),
                "{name}: {text}"
            );
            assert_eq!(one(name), (back.to_owned(), SHIFT_JIS));
        }
    }

    /// 西欧の図面は cp1252 で書く。`£` などを全角に変えない。
    #[test]
    fn western_names_are_written_in_cp1252() {
        for name in ["CAFé", "BüRO", "£5 — ¥6"] {
            let report = write::write_to_string(&drawing(&[name], &[]));
            assert!(report.text.contains("9\n$DWGCODEPAGE\n3\nANSI_1252\n"));
            let clean = sanitize_layer_name(name);
            assert!(report.text.contains(&format!("0\nLAYER\n2\n{clean}\n")));
            assert_eq!(one(name), (clean, "Windows-1252（西ヨーロッパ）"));
        }
        // cp1252 で書くと UTF-8 に見えて `é` に戻ってしまう名前は、番号で書く。
        assert_eq!(one("Ã©"), ("Ã©".to_owned(), SHIFT_JIS));
        // 日本語が 1 つでもあれば cp932。
        let (layers, _, encoding) = read_back(&drawing(&["CAFé", "壁"], &[]));
        assert_eq!(
            (layers, encoding),
            (vec!["CAFé".to_owned(), "壁".to_owned()], SHIFT_JIS)
        );
    }

    /// UTF-8 にも見える名前ばかりがいくつ並んでも、同じ名前に戻る。
    #[test]
    fn many_names_that_look_like_utf8() {
        // 1 バイト目が 0xC2〜0xDF、2 バイト目が 0x80〜0xBF なら、正しい UTF-8 の 1 文字に見える。
        let kana = ('ﾂ'..='ﾟ').flat_map(|a| ('｡'..='ｿ').map(move |b| String::from_iter([a, b])));
        let latin = ('Â'..='ß').flat_map(|a| ('°'..='¿').map(move |b| String::from_iter([a, b])));
        let mut escaped = 0;
        for names in [kana.collect::<Vec<_>>(), latin.collect()] {
            for count in (1..200).chain([names.len()]) {
                let doc = drawing(&names[..count], &[]);
                assert_eq!(read_back(&doc).0, names[..count], "{count} 個");
                escaped += usize::from(write::write_to_string(&doc).text.contains("\\U+"));
            }
        }
        assert!(escaped > 200, "番号で書く道を通っていない: {escaped}");
    }

    /// 字を書き換えて同じになる名前と、大文字と小文字だけが違う名前は、番号を付けて分ける。
    #[test]
    fn names_that_become_the_same_are_numbered() {
        // 後ろの 3 つはミューとマイクロ。大文字はどちらも `Μ` で、マイクロは cp932 に無い。
        let same = [
            ("A〜B", "A～B"),
            ("A～B", "A～B_2"),
            ("Ａ", "Ａ"),
            ("ａ", "ａ_2"),
            ("Wall", "WALL"),
            ("WALL", "WALL_2"),
            ("WALL_2", "WALL_2_2"),
            ("wall", "WALL_3"),
            ("\u{3BC}", "\u{3BC}"),
            ("\u{B5}", "\u{B5}_2"),
            ("\u{3BC}_2", "\u{3BC}_2_2"),
        ];
        let (names, want): (Vec<_>, Vec<_>) = same.into_iter().unzip();
        let (layers, blocks, _) = read_back(&drawing(&names, &names));
        assert_eq!(layers, want);
        assert_eq!(blocks, want);
    }

    /// 用紙を指す名前のコンポーネントは、頭に `_` を付けて書く。レイヤの名前はそのまま。
    #[test]
    fn parts_named_like_a_sheet_come_back() {
        let names = [
            "$Model_Space",
            "_$MODEL_SPACE",
            "$PAPER_SPACE0",
            "*Paper_Space",
        ];
        let (layers, blocks, _) = read_back(&drawing(&names[..1], &names));
        assert_eq!(layers, ["$MODEL_SPACE"]);
        let want = [
            "_$MODEL_SPACE",
            "_$MODEL_SPACE_2",
            "_$PAPER_SPACE0",
            "_PAPER_SPACE",
        ];
        assert_eq!(blocks, want);
    }
}
