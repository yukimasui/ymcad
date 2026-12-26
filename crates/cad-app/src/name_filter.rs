//! 名前の一部で一覧を絞る（レイヤパネル、ADR-0071）。言葉の比べ方は、コマンドの一覧（ADR-0072）も使う。

/// 半角カタカナ `ｦ`（U+FF66）から `ﾝ` までに当たる、ひらがな。
const HALF_KANA: &str =
    "をぁぃぅぇぉゃゅょっーあいうえおかきくけこさしすせそたちつてとなにぬねのはひふへほまみむめもやゆよらりるれろわん";

/// 全角・半角、大文字・小文字、ひらがな・カタカナの違いを落とした形。
pub fn fold(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        let mark = match c {
            '\u{FF9E}' | '\u{3099}' => 1,
            '\u{FF9F}' | '\u{309A}' => 2,
            _ => 0,
        };
        if mark > 0 {
            // 濁点・半濁点が別の文字なら、前の字と合わせる。
            if let Some(joined) = out.pop().map(|last| with_mark(last, mark)) {
                out.push(joined);
            }
            continue;
        }
        let c = match c {
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            '\u{3000}' => ' ',
            '\u{FF66}'..='\u{FF9D}' => {
                let nth = c as usize - 0xFF66;
                HALF_KANA.chars().nth(nth).unwrap_or(c)
            }
            'ァ'..='ヶ' => char::from_u32(c as u32 - 0x60).unwrap_or(c),
            c => c,
        };
        out.extend(c.to_lowercase());
    }
    out
}

/// ひらがな `c` に、濁点（1）か半濁点（2）を付ける。付かない字はそのまま。
fn with_mark(c: char, mark: u32) -> char {
    let takes = match c {
        'う' => return if mark == 1 { 'ゔ' } else { c },
        'は' | 'ひ' | 'ふ' | 'へ' | 'ほ' => true,
        'か'..='と' => mark == 1 && "かきくけこさしすせそたちつてと".contains(c),
        _ => false,
    };
    let marked = takes.then(|| char::from_u32(c as u32 + mark)).flatten();
    marked.unwrap_or(c)
}

/// 打った言葉で名前を絞るもの。空白で区切ると、全部を含む名前だけになる。
#[derive(Debug, Default)]
pub struct NameFilter {
    words: Vec<String>,
}

impl NameFilter {
    /// 打った文字から作る。
    #[must_use]
    pub fn new(typed: &str) -> Self {
        let words = fold(typed);
        Self {
            words: words.split_whitespace().map(str::to_owned).collect(),
        }
    }

    /// 何も打っていないか。
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    /// `name` が当てはまるか。
    #[must_use]
    pub fn matches(&self, name: &str) -> bool {
        if self.is_empty() {
            return true;
        }
        let name = fold(name);
        self.words.iter().all(|word| name.contains(word.as_str()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_way_it_is_written_does_not_matter() {
        for (typed, name) in [
            ("wall", "A-WALL-01"),
            ("ＷＡＬＬ", "a-wall-01"),
            ("かべ", "1F カベ"),
            ("ｶﾞﾗｽ", "窓ガラス"),
            ("がらす", "ｶﾞﾗｽ"),
            ("ぱいぷ", "ﾊﾟｲﾌﾟ"),
            ("ヴィラ", "ｳﾞｨﾗ"),
            ("ガ", "カ\u{3099}"),
            ("カーテン", "ｶｰﾃﾝ"),
            ("01 wall", "A-WALL-01"),
            ("", "何でも"),
            ("　", "何でも"),
        ] {
            assert!(NameFilter::new(typed).matches(name), "{typed} → {name}");
        }
        for (typed, name) in [("か", "ガ"), ("wall 02", "A-WALL-01"), ("壁", "柱")] {
            assert!(!NameFilter::new(typed).matches(name), "{typed} → {name}");
        }
    }
}
