//! プロンプトの文字列を読む（Issue #27 段階 2）。
//!
//! 各ツールのプロンプトは書式がそろっていない（`[閉じる(C)]`・`[X / Y]`・`[はい(Y)/いいえ(N)] <N>`・
//! `<Enter で終了>`・`<R でリセット>`・`(Enter で削除)`・`(空の Enter・Esc で取り消し)`・
//! `（番号で選べます）` など）。ツールを書き換えずに「今できること」を組み立てるため、
//! ここで 1 か所で読む。**どんな文字列でも失敗しない（全域関数）**。読めない部分は捨てずに
//! 「添え書き」として残す。
//!
//! 画面下のプロンプトの、押せる選択肢（`cmdline/options.rs`）も、ここで読んだものから作る。
//!
//! **egui に依存しない純粋関数だけを置く。** 全ツールの全段階のプロンプトを読めることは
//! テスト（ソースの走査と、実際にツールを動かすもの）で確かめる。

/// プロンプトが求めているもの。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ask {
    /// 何もしていない（`コマンド:`）。
    Command,
    /// 点（`…点を指定`・`…の角を指定`・`…する側を指定`・`…位置を指定`）。
    Point,
    /// 値（`半径を指定`・`回転角を指定` など）。中身は値の名前。
    Value(String),
    /// 図形の選択（`…を選択`）。
    Select,
    /// 図形をクリックで指す（`…をクリック`）。
    Click,
    /// 文字を打つ（`…を入力`・`…名:`）。中身は打つものの名前。
    Text(String),
    /// オプションから選ぶだけ（`[はい(Y)/いいえ(N)]`・`[X / Y]`・`ZOOM オプションを指定`）。
    Choice,
    /// どれとも読めない。
    Unknown,
}

/// オプション 1 つ（`閉じる(C)` → キー `C`・名前 `閉じる`）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromptOption {
    /// 打つキー（`C`・`2P`）。
    pub key: String,
    /// 名前（`閉じる`）。`[X / Y]` のように名前の無いものは空。
    pub label: String,
}

impl PromptOption {
    /// プロンプトに書いてあるとおりの字（`閉じる(C)`・`角丸の半径(F)=10`・`X`）。
    #[must_use]
    pub fn as_written(&self) -> String {
        if self.label.is_empty() {
            return self.key.clone();
        }
        let at = self.label.find('=').unwrap_or(self.label.len());
        let (name, value) = self.label.split_at(at);
        format!("{name}({}){value}", self.key)
    }
}

/// `A で B` の形の添え書き（`<Enter で終了>` → キー `Enter`・意味 `終了`）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyNote {
    /// 押すもの（`Enter`・`R`・`空の Enter・Esc`）。
    pub key: String,
    /// 何が起きるか（`終了`・`リセット`・`取り消し`）。
    pub meaning: String,
}

/// 読んだプロンプト。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prompt {
    /// 指示の本文（括弧と末尾の `:` を除いた 1 行目。`線分の次の点を指定`）。
    pub head: String,
    /// 求めているもの。
    pub ask: Ask,
    /// 点の代わりに打てる値の名前（`文字の高さか、高さを測る 1 点目を指定` の `文字の高さ`）。
    pub or_value: Option<String>,
    /// `[...]` のオプション。
    pub options: Vec<PromptOption>,
    /// `<Enter で終了>`・`<R でリセット>`・`(Enter で削除)` のような、キーと意味の添え書き。
    pub keys: Vec<KeyNote>,
    /// `<N>` のような既定の答え（空 Enter で選ばれる）。
    pub default: Option<String>,
    /// それ以外の添え書き（`(複写 2 個)`・`<コピー>`・`（番号で選べます）`）。
    pub notes: Vec<String>,
}

impl Prompt {
    /// `key` を打って選べるオプションがあるか。
    #[must_use]
    pub fn has_option(&self, key: &str) -> bool {
        self.options.iter().any(|o| o.key == key)
    }

    /// 空の `Enter`（右クリックも同じ）の役目を案内しているか（`<Enter で終了>`・既定の答え `<N>`）。
    #[must_use]
    pub fn offers_enter(&self) -> bool {
        self.default.is_some() || self.keys.iter().any(|k| k.key.contains("Enter"))
    }

    /// まだ要るものを頼む文（`円の半径を指定してください（やめるときは Esc）`）。
    #[must_use]
    pub fn request(&self) -> String {
        let head = &self.head;
        let please = match &self.ask {
            Ask::Text(_) if !head.ends_with("を入力") => format!("{head}を入力してください"),
            Ask::Choice if !self.options.is_empty() => {
                let keys: Vec<&str> = self.options.iter().map(|o| o.key.as_str()).collect();
                format!("{} のどれかを選んでください", keys.join(" / "))
            }
            _ => format!("{head}してください"),
        };
        format!("{please}（やめるときは Esc）")
    }
}

/// プロンプトを読む。どんな文字列でも失敗しない。
///
/// 2 行目以降（一覧や例）は読まない。1 行目に指示と括弧がまとまっているため。
#[must_use]
pub fn parse(prompt: &str) -> Prompt {
    let first = prompt.lines().next().unwrap_or_default().trim();
    let first = first
        .strip_suffix(':')
        .or_else(|| first.strip_suffix('：'))
        .unwrap_or(first)
        .trim_end();

    let mut head = String::new();
    let mut options = Vec::new();
    let mut keys = Vec::new();
    let mut default = None;
    let mut notes = Vec::new();

    let mut rest = first;
    while let Some((before, open, inner, after)) = next_group(rest) {
        head.push_str(before);
        match open {
            '[' => options.extend(parse_options(inner)),
            _ => match parse_key_note(inner) {
                Some(k) => keys.push(k),
                None if open == '<' && is_key(inner.trim()) => {
                    default = Some(inner.trim().to_owned());
                }
                None => notes.push(inner.trim().to_owned()),
            },
        }
        rest = after;
    }
    head.push_str(rest);
    let head = head.split_whitespace().collect::<Vec<_>>().join(" ");
    let ask = classify(&head, &options);
    let or_value = head
        .split_once("か、")
        .filter(|_| ask == Ask::Point)
        .map(|(value, _)| unquote(value));
    Prompt {
        head,
        ask,
        or_value,
        options,
        keys,
        default,
        notes,
    }
}

/// 1 行目を、`room` に入るように折る。折るのは、空白と、選択肢の `/` の後だけ。
///
/// 任せると漢字の間でも折れて、「文/字の位置(L)」のように、選択肢が途中で分かれる。1 つで `room` を
/// 超えるもの（長い指示の文）は、折らずに残す。`width` … 字の幅。
#[must_use]
pub fn fold(prompt: &str, room: f32, width: impl Fn(&str) -> f32) -> String {
    let (first, rest) = prompt.split_at(prompt.find('\n').unwrap_or(prompt.len()));
    let (mut done, mut line) = (String::new(), String::new());
    for piece in pieces(first) {
        if !line.is_empty() && width(format!("{line}{piece}").trim_end()) > room {
            done.push_str(line.trim_end());
            done.push('\n');
            line.clear();
        }
        line.push_str(piece);
    }
    done + &line + rest
}

/// 折ってよい所で分ける。`<Enter で 10 のまま>` の中では折らない。
fn pieces(line: &str) -> Vec<&str> {
    let (mut out, mut start) = (Vec::new(), 0);
    let (mut in_options, mut in_key) = (false, false);
    for (i, c) in line.char_indices() {
        match c {
            '[' => in_options = true,
            ']' => in_options = false,
            '<' => in_key = true,
            '>' => in_key = false,
            _ => {}
        }
        let end = i + c.len_utf8();
        let is_before_space = line[end..].starts_with(' ');
        // `[X / Y]` は `/` の後の空白で折る。
        let can_fold = match c {
            '/' => in_options && !is_before_space,
            ' ' => !in_key && (!in_options || line[..i].ends_with('/')),
            _ => false,
        };
        if can_fold {
            out.push(&line[start..end]);
            start = end;
        }
    }
    out.push(&line[start..]);
    out
}

/// 次の括弧のまとまり（`[...]`・`<...>`・`(...)`・`（...）`）を探し、
/// (前, 開き括弧, 中身, 後ろ) を返す。閉じていなければ `None`（残りは本文のまま）。
///
/// 括弧は入れ子になりうる（`[閉じる(C)]`）ので、同じ種類の括弧の深さを数える。
fn next_group(s: &str) -> Option<(&str, char, &str, &str)> {
    let (start, open) = s
        .char_indices()
        .find(|(_, c)| matches!(c, '[' | '<' | '(' | '（'))?;
    let close = match open {
        '[' => ']',
        '<' => '>',
        '(' => ')',
        _ => '）',
    };
    let inner_start = start + open.len_utf8();
    let mut depth = 1;
    for (i, c) in s[inner_start..].char_indices() {
        if c == open {
            depth += 1;
        } else if c == close {
            depth -= 1;
            if depth == 0 {
                let end = inner_start + i;
                return Some((
                    &s[..start],
                    open,
                    &s[inner_start..end],
                    &s[end + close.len_utf8()..],
                ));
            }
        }
    }
    None
}

/// `[閉じる(C)]`・`[水平(H)/垂直(V)]`・`[X / Y]`・`[はい(Y)/いいえ(N)]` の中身を読む。
fn parse_options(inner: &str) -> Vec<PromptOption> {
    inner
        .split('/')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|item| match next_group(item) {
            // `(KEY)` の後ろに続く文字も捨てずに名前へ残す（`角丸の半径(F)=10` → `角丸の半径=10`）。
            Some((before, '(' | '（', key, after)) if is_key(key.trim()) => PromptOption {
                key: key.trim().to_owned(),
                label: format!("{}{}", before.trim(), after.trim()),
            },
            _ if is_key(item) => PromptOption {
                key: item.to_owned(),
                label: String::new(),
            },
            _ => PromptOption {
                key: String::new(),
                label: item.to_owned(),
            },
        })
        .collect()
}

/// `Enter で終了`・`R でリセット`・`空の Enter・Esc で取り消し` を読む。
/// 押すものが `Enter`・`Esc` を含むか、キー（`R`）のときだけ。
fn parse_key_note(inner: &str) -> Option<KeyNote> {
    let (key, meaning) = inner.split_once(" で")?;
    let key = key.trim();
    let meaning = meaning.trim();
    let is_press = key.contains("Enter") || key.contains("Esc") || is_key(key);
    (is_press && !meaning.is_empty()).then(|| KeyNote {
        key: key.to_owned(),
        meaning: meaning.to_owned(),
    })
}

/// オプションのキーとして読める文字列か（半角の英大文字と数字、1〜3 文字）。
fn is_key(s: &str) -> bool {
    (1..=3).contains(&s.len())
        && s.chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        && s.chars().any(|c| c.is_ascii_uppercase())
}

/// 本文とオプションから、求めているものを決める。
fn classify(head: &str, options: &[PromptOption]) -> Ask {
    if head == "コマンド" {
        return Ask::Command;
    }
    if head.contains("を選択") {
        return Ask::Select;
    }
    if head.contains("をクリック") {
        return Ask::Click;
    }
    if let Some(subject) = head.strip_suffix("を入力") {
        return Ask::Text(unquote(subject));
    }
    if head.ends_with('名') {
        return Ask::Text(unquote(head));
    }
    if let Some(subject) = head.strip_suffix("を指定") {
        let subject = subject.trim();
        if subject.ends_with("オプション") {
            return Ask::Choice;
        }
        if names_a_point(subject) {
            return Ask::Point;
        }
        return Ask::Value(unquote(subject));
    }
    let asks_which = head.contains('?') || head.contains('？') || head.contains("どちら");
    if asks_which && !options.is_empty() {
        return Ask::Choice;
    }
    Ask::Unknown
}

/// `…を指定` の `…` が点の名前か（違えば値）。
///
/// 角には、矩形の角（`1 つ目の角`。点）と、回す角（`回転角`。数値）がある。`の角` だけを点と読む。
/// 言葉だけからの見分けなので、プロンプトを足して外れたら、実際に受け付けるものと比べるテスト
/// （`session/hint_tests.rs` の `the_guidance_matches_what_each_prompt_accepts`）が落ちる。
fn names_a_point(subject: &str) -> bool {
    subject.contains('点')
        || ["の角", "側", "位置"]
            .iter()
            .any(|end| subject.ends_with(end))
}

/// 打つものの名前から、前置き（`束縛する`）や引用（`「幅」の`）はそのまま、前後の空白だけ落とす。
fn unquote(s: &str) -> String {
    s.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opt(key: &str, label: &str) -> PromptOption {
        PromptOption {
            key: key.to_owned(),
            label: label.to_owned(),
        }
    }

    fn key(key: &str, meaning: &str) -> KeyNote {
        KeyNote {
            key: key.to_owned(),
            meaning: meaning.to_owned(),
        }
    }

    #[test]
    fn line_next_point_with_close_and_enter() {
        let p = parse("線分の次の点を指定 [閉じる(C)/元に戻す(U)] <Enter で終了>:");
        assert_eq!(p.head, "線分の次の点を指定");
        assert_eq!(p.ask, Ask::Point);
        assert_eq!(p.options, vec![opt("C", "閉じる"), opt("U", "元に戻す")]);
        assert_eq!(p.keys, vec![key("Enter", "終了")]);
        assert_eq!(p.default, None);
        assert!(p.notes.is_empty());
    }

    #[test]
    fn a_value_or_a_point() {
        let p = parse("文字の高さか、高さを測る 1 点目を指定 <Enter で 2.5 のまま>:");
        assert_eq!(p.ask, Ask::Point);
        assert_eq!(p.or_value.as_deref(), Some("文字の高さ"));
        assert_eq!(p.keys, vec![key("Enter", "2.5 のまま")]);
        assert_eq!(parse("円の中心点を指定:").or_value, None);
    }

    #[test]
    fn several_options_separated_by_slashes() {
        let p = parse("点を指定 [水平(H)/垂直(V)/角度(A)/オフセット(O)]:");
        assert_eq!(p.ask, Ask::Point);
        assert_eq!(
            p.options,
            vec![
                opt("H", "水平"),
                opt("V", "垂直"),
                opt("A", "角度"),
                opt("O", "オフセット")
            ]
        );
    }

    #[test]
    fn two_letter_keys() {
        let p = parse("円の中心点を指定 [2点(2P)]:");
        assert_eq!(p.options, vec![opt("2P", "2点")]);
        assert_eq!(p.ask, Ask::Point);
    }

    #[test]
    fn yes_no_with_a_default() {
        let p = parse("元のオブジェクトを消去しますか? [はい(Y)/いいえ(N)] <N>:");
        assert_eq!(p.ask, Ask::Choice);
        assert_eq!(p.options, vec![opt("Y", "はい"), opt("N", "いいえ")]);
        assert_eq!(p.default.as_deref(), Some("N"));
    }

    /// オプションの `(KEY)` より後ろの文字も捨てない（全域・何も捨てない）。
    #[test]
    fn text_after_the_key_is_kept() {
        let p = parse("点を指定 [コピー(C)する/2点(2P)目]:");
        assert_eq!(p.options, vec![opt("C", "コピーする"), opt("2P", "2点目")]);
        let p = parse("点を指定 [(C)閉じる]:");
        assert_eq!(p.options, vec![opt("C", "閉じる")]);
        let p = parse("矩形の 1 つ目の角を指定 [角丸の半径(F)=2.5]:");
        assert_eq!(p.options, vec![opt("F", "角丸の半径=2.5")]);
        assert_eq!(p.ask, Ask::Point);
    }

    #[test]
    fn keys_without_labels() {
        let p = parse("「線分 1 の始点」のどちらを動かすか [X / Y]:");
        assert_eq!(p.ask, Ask::Choice);
        assert_eq!(p.options, vec![opt("X", ""), opt("Y", "")]);
    }

    #[test]
    fn ascii_and_full_width_parentheses() {
        let p = parse("オブジェクトを選択 (Enter で削除):");
        assert_eq!(p.ask, Ask::Select);
        assert_eq!(p.keys, vec![key("Enter", "削除")]);

        let p = parse("パラメータで動かしたい点をクリック（編集中でなければ名前を入力）:");
        assert_eq!(p.ask, Ask::Click);
        assert_eq!(p.notes, vec!["編集中でなければ名前を入力".to_owned()]);
    }

    #[test]
    fn grip_prompt() {
        let p = parse("** 端点 ** 点を指定 (空の Enter・Esc で取り消し):");
        assert_eq!(p.ask, Ask::Point);
        assert_eq!(p.keys, vec![key("空の Enter・Esc", "取り消し")]);
    }

    #[test]
    fn values_and_their_names() {
        assert_eq!(
            parse("円の半径を指定 [直径(D)]:").ask,
            Ask::Value("円の半径".to_owned())
        );
        assert_eq!(
            parse("回転角度を指定 <コピー>:").ask,
            Ask::Value("回転角度".to_owned())
        );
        assert_eq!(parse("回転角度を指定 <コピー>:").notes, vec!["コピー"]);
        assert_eq!(
            parse("回転角を指定 <Enter で 0>:").ask,
            Ask::Value("回転角".to_owned()),
            "「角」で終わっても、矩形の角ではない"
        );
        assert_eq!(
            parse("倍率を指定 <Enter で 1>:").keys,
            vec![key("Enter", "1")]
        );
    }

    #[test]
    fn points_by_their_names() {
        for p in [
            "矩形の 1 つ目の角を指定:",
            "矩形のもう一方の角を指定:",
            "オフセットする側を指定:",
            "対称軸の 2 点目を指定:",
            "基点を指定:",
            "挿入位置を指定:",
            "目的点を指定 <Enter で終了> (複写 3 個):",
        ] {
            assert_eq!(parse(p).ask, Ask::Point, "{p}");
        }
        assert_eq!(
            parse("目的点を指定 <Enter で終了> (複写 3 個):").notes,
            vec!["複写 3 個"]
        );
    }

    #[test]
    fn text_prompts() {
        assert_eq!(
            parse("グループ名を入力 <Enter で既定名>:").ask,
            Ask::Text("グループ名".to_owned())
        );
        assert_eq!(
            parse("差し替えるコンポーネント名:").ask,
            Ask::Text("差し替えるコンポーネント名".to_owned())
        );
        let p = parse("「幅」の値を入力 <R でリセット>:\n\u{3000}900");
        assert_eq!(p.ask, Ask::Text("「幅」の値".to_owned()));
        assert_eq!(p.keys, vec![key("R", "リセット")]);
    }

    #[test]
    fn zoom_options_are_a_choice() {
        let p = parse("ZOOM オプションを指定 [全体(A)/範囲(E)]:");
        assert_eq!(p.ask, Ask::Choice);
        assert_eq!(p.options, vec![opt("A", "全体"), opt("E", "範囲")]);
    }

    #[test]
    fn idle() {
        assert_eq!(parse("コマンド:").ask, Ask::Command);
    }

    /// どんな文字列でも落ちない。閉じていない括弧は本文に残る。
    #[test]
    fn total_on_odd_input() {
        for s in [
            "",
            ":",
            "[",
            "<",
            "(",
            "（",
            "]",
            "[[[",
            "a [b(c] d",
            "<Enter で>",
            "[(C)]",
            "点を指定 [閉じる(C)",
            "\n\n",
            "（）",
            "<>",
            "[/]",
        ] {
            let _ = parse(s);
        }
        assert_eq!(parse("点を指定 [閉じる(C)").head, "点を指定 [閉じる(C)");
        assert_eq!(parse("何か").ask, Ask::Unknown);
    }

    /// 選択肢と `<Enter で…>` の途中では折らない。入るなら 1 行のまま。
    #[test]
    fn a_prompt_folds_only_between_options() {
        let width = |s: &str| {
            s.chars()
                .map(|c| if c.is_ascii() { 1.0 } else { 2.0 })
                .sum()
        };
        let text = "位置を指定（水平） [水平(H)/文字の位置(L)] <Enter で 10 のまま>:\n例: 1/2 と 3";
        assert_eq!(fold(text, 100.0, width), text);
        assert_eq!(
            fold(text, 30.0, width),
            "位置を指定（水平） [水平(H)/\n文字の位置(L)]\n<Enter で 10 のまま>:\n例: 1/2 と 3"
        );
        assert_eq!(fold("向き [X / Y]:", 9.0, width), "向き [X /\nY]:");
        let long = "とても長い指示の文 [閉じる(C)]:";
        assert_eq!(fold(long, 12.0, width), "とても長い指示の文\n[閉じる(C)]:");
    }
}
