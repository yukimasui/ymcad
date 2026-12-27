//! 「今できること」（Issue #27 段階 2）を組み立てる。
//!
//! コマンドの実行中、今の段階で使える操作を短く並べる。**各ツールは書き換えない。**
//! 今ある情報だけから組み立てる:
//!
//! - プロンプト（`cmdline/prompt.rs` で読む）… 何を求めているか・オプション・`Enter` の意味
//! - `Session` の状態（[`Stage`]）… 選択待ちか・図形を指す段階か・グリップを掴んでいるか・基準点があるか
//! - 寸法入力の欄（[`DimHint`]）… 入力中の欄・固定の有無で `Tab` / `Esc` の意味が変わる
//! - 作図補助（[`Assists`]）… F3 / F8 / F10 が効く段階だけ、今の状態を 2 行目に薄く出す
//!
//! **egui に依存しない純粋関数だけを置く。** 設計判断は ADR-0048（段階 2 の追記）。

use super::dimension::{DimKind, Field};
use super::prompt::{self, Ask};
use crate::session::{AimChoice, CORNER_PROMPT};
use crate::snap::{SnapOnce, SnapStatus};
use cad_core::snap::SnapKind;

/// 操作 1 つ。キーを先に書いて目で拾いやすくする（`C 閉じる`）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Action {
    /// 押すもの・すること（`クリック`・`C`・`Enter`）。空なら添え書きだけ。
    pub key: String,
    /// 何が起きるか（`閉じる`）。空ならキーだけ（`[X / Y]` の `X`）。
    pub text: String,
}

impl Action {
    fn new(key: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            text: text.into(),
        }
    }
}

/// `Session` から見た、いまの段階。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stage {
    /// 図形の選択を待っている（`オブジェクトを選択`）。
    pub selecting: bool,
    /// グリップを掴んでいる（Issue #30）。
    pub gripping: bool,
    /// クリックを図形の指定として受け取る段階（TRIM・FILLET など）。
    pub wants_entity: bool,
    /// 図形を指す段階で、クリックのほかにマウスでできること（`Tool::pointer_hints`）。
    pub pointer_hints: &'static [(&'static str, &'static str)],
    /// プロンプトには書ききれないオプション（`Tool::option_hints`）。
    pub option_hints: &'static [(&'static str, &'static str)],
    /// クリックを、点の位置ではなく側だけに使う段階（`Tool::takes_side`）。
    pub takes_side: bool,
    /// 相対座標・値をクリックで指すときの基準点がある（`Tool::last_point`）。
    pub has_base: bool,
    /// いまのコマンドに基準点が無く、相対座標は前のコマンドの点から測る（`Session::relative_base`）。
    pub borrows_base: bool,
    /// `Ctrl+Z` で 1 手戻れる（戻る手があり、キーが入力欄の文字に取られない。ADR-0052）。
    pub can_step_back: bool,
    /// 数値を打ちかけている間のクリックが、`Enter` と同じくその数値で確定する
    /// （`Tool::click_confirms_typed`）。
    pub click_confirms: bool,
    /// 打ちかけの文字があると、クリックはその位置や図形を使わない段階（値で決まるか、断られる。
    /// `Session::settles_typed`）。
    pub settles_typed: bool,
    /// 打ちかけの文字があると、`Esc` は文字だけを消す（`Session::escape_clears_typed`）。
    pub escape_clears: bool,
    /// 打った言葉が、コマンドの名前でも図面の文字になる段階（`Tool::keeps_words_as_typed`）。
    pub words_become_text: bool,
    /// 始めから入れてある文字を変えてあり、`Esc` はその文字に戻す（`CommandLine::offer_text`）。
    pub escape_restores: bool,
    /// `Esc` がコマンドの中断の代わりにすること（次の 1 点の絞り込みをやめる、など）。
    pub esc: Option<&'static str>,
}

/// 寸法入力（Issue #20 段階 B）に参加している段階での、`Tab` / `Enter` / `Esc` の効き目。
///
/// **ここで判定し直さない。** コマンドラインが実際のキー処理（`DimState::tab_in` / `enter_values` /
/// `escape`）を状態の写しで動かした結果を詰めて渡す（`CommandLine::dim_hint`）。判定を二重に書くと、
/// `-` だけ（打ちかけ）・座標を打ちかけ・オプションの文字を打った、のような場合にずれる（PR #104 のレビュー）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DimHint {
    /// 欄の見せ方（「長さ」「角度」か「半径」だけか）。
    pub kind: DimKind,
    /// 欄が出ていれば、入力中の欄（「数字 長さ」）。座標などを打って欄が消えていれば `None`。
    pub field: Option<Field>,
    /// `Tab` を押したら起きること。何も起きない（座標を打ちかけ・打ちかけの数値で断られる）なら `None`。
    pub tab: Option<DimTab>,
    /// `Enter` が欄の値で確定するか。
    pub enter_confirms: bool,
    /// `Esc` が固定・入力を外すか（外すなら中断はしない）。外さなければ `None`（中断）。
    pub esc: Option<EscClears>,
}

/// 寸法入力の `Tab` の効き目。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DimTab {
    /// 打った値で今の欄を固定して、次の欄へ移る。
    LockAndMove { locked: Field, to: Field },
    /// 打った値で今の欄を固定する（欄は移らない。半径の 1 欄）。
    Lock(Field),
    /// 固定せずに次の欄へ移る。
    Move(Field),
}

/// 寸法入力の `Esc` が外すもの。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EscClears {
    /// 固定（錠前）がある。
    pub locks: bool,
    /// 入力欄に文字がある。
    pub input: bool,
}

/// 作図補助の、いま実際に効いている状態。効かない段階では `None`。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Assists {
    /// オブジェクトスナップ（F3）が効く段階なら、その状態。
    pub osnap: Option<SnapStatus>,
    /// グリッドへの吸い付き（F9）が入っていて、効く段階か。切のときは出さない（ふだんは使わない）。
    pub grid: bool,
    /// 線を指しているのに、最近点がオフなので吸い付いていないか。`NEA` を教える。
    pub beside_line: bool,
    /// 直交（F8）・極（F10）が効く段階（基準点のある点の指定）なら、その状態。
    pub tracking: Option<Tracking>,
}

/// 直交・極の状態。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tracking {
    /// 直交が**実際に効いているか**（Shift の一時反転を反映した後。Issue #36、ADR-0049）。
    pub ortho: bool,
    /// 極の設定がオンか（直交が効いていれば、直交が優先されて効かない）。
    pub polar: bool,
    /// Shift で直交を一時反転している。
    pub shift: bool,
}

/// 1 手戻るオプションのキー（`[元に戻す(U)]`）。どのコマンドでも `Session` が扱う（ADR-0052）。
const STEP_BACK_OPTION: &str = "U";

/// 組み立てた「今できること」。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Actions {
    /// 操作。入力のしかた → オプション → 添え書き → 1 つ戻す → `Enter` → `Esc` の順。
    pub items: Vec<Action>,
    /// 2 行目に薄く出す作図補助の状態（効かない段階では空）。
    pub status: Vec<Action>,
    /// 最後の行に、操作と同じ濃さで出す、いま指している所で役に立つもの。
    pub tip: Option<Action>,
}

/// プロンプトと段階から「今できること」を組み立てる。
///
/// `typed` … 入力欄に、確定すれば送られる文字がある（空・数値の打ちかけ `-` だけ、は含まない）。
/// このとき `Enter` は打った内容で確定する（プロンプトの `<Enter で終了>` などは空の Enter の意味）。
#[must_use]
pub fn build(
    prompt_text: &str,
    stage: Stage,
    dim: Option<DimHint>,
    typed: bool,
    assists: Assists,
) -> Actions {
    let p = prompt::parse(prompt_text);
    let mut notes = p.notes.clone();
    let mut items = Vec::new();
    let mut enter: Option<Action> = None;
    let mut esc = Some(Action::new("Esc", "中断"));
    // 点やクリックで決める段階か（作図補助の状態を出すか）。
    let mut pointing = false;

    if prompt_text == CORNER_PROMPT {
        items.push(Action::new("クリック", "囲む（左→右は窓、右→左は交差）"));
    } else if stage.selecting || p.ask == Ask::Select {
        items.extend([
            Action::new("クリック", "選ぶ"),
            Action::new("左→右ドラッグ", "窓選択"),
            Action::new("右→左ドラッグ", "交差選択"),
            Action::new("Shift+クリック", "外す"),
            Action::new("Ctrl+A", "全選択"),
        ]);
    } else if stage.wants_entity || p.ask == Ask::Click {
        // 「…の中をクリック」は、図形ではなく線で囲まれた所を指す（HATCH）。
        let is_inside = p.head.contains("の中をクリック");
        let what = ["図形を指す", "線で囲まれた所を指す"][usize::from(is_inside)];
        if !(typed && stage.settles_typed) {
            items.push(Action::new("クリック", what));
            let extra = stage.pointer_hints.iter();
            items.extend(extra.map(|(key, text)| Action::new(*key, *text)));
        }
        if let Some(d) = dim {
            items.extend(dimension_items(d));
        }
    } else if stage.gripping || p.ask == Ask::Point {
        pointing = true;
        let what = match (stage.gripping, stage.takes_side) {
            (true, _) => "移動先",
            (false, true) => "置く側",
            (false, false) => "点",
        };
        if let Some(value) = &p.or_value {
            items.push(Action::new("数字", value.clone()));
        }
        if !(typed && stage.settles_typed) || stage.takes_side {
            items.push(Action::new("クリック", what));
        }
        if let Some(d) = dim {
            items.extend(dimension_items(d));
        }
        items.push(Action::new("x,y", "座標"));
        // 相対座標は直前の点から数えるので、まだ無ければ（1 点目など）断られる。
        if stage.has_base {
            items.push(Action::new("@x,y", "相対"));
        } else if stage.borrows_base {
            items.push(Action::new("@x,y", "前の点から"));
        }
    } else {
        match &p.ask {
            Ask::Value(name) => {
                // いまの値は、押せるものの並びに混ぜずに、値の名前に添える。
                let now = notes.iter().position(|n| n.starts_with("いま "));
                let now = now.map(|i| format!("（{}）", notes.remove(i)));
                items.push(Action::new("数字", name.clone() + &now.unwrap_or_default()));
                if stage.has_base {
                    pointing = true;
                    // 打った値で決まる間は、下の「入力を確定」にまとめる。
                    if !(typed && (stage.click_confirms || stage.settles_typed)) {
                        items.push(Action::new("クリック", "指して決める"));
                    }
                }
            }
            Ask::Text(name) => {
                items.push(Action::new("", text_to_type(name)));
                enter = Some(Action::new("Enter", "確定"));
            }
            // 選ぶだけ（オプションを下で並べる）・読めないもの。Point / Select / Click は上で扱い済み。
            _ => {}
        }
    }

    // オプション（キーを先に）。
    items.extend(
        p.options
            .iter()
            .filter(|o| !o.key.is_empty())
            .map(|o| Action::new(o.key.clone(), o.label.clone())),
    );
    let more = stage.option_hints.iter();
    items.extend(more.map(|(key, text)| Action::new(*key, *text)));
    // `<Enter で終了>`・`<R でリセット>`・`(空の Enter・Esc で取り消し)`。
    for k in &p.keys {
        if k.key.contains("Enter") || k.key.contains("Esc") {
            if k.key.contains("Esc") {
                esc = None;
            }
            enter = Some(Action::new(k.key.clone(), k.meaning.clone()));
        } else {
            items.push(Action::new(k.key.clone(), k.meaning.clone()));
        }
    }
    if let Some(d) = &p.default {
        enter = Some(Action::new("Enter", format!("{d}（既定）")));
    }
    items.extend(notes.into_iter().map(|n| Action::new("", n)));
    // 1 手戻る（`Ctrl+Z`）。戻る手があればどのコマンドでも出すので、プロンプトの `[…]` には点を続けて
    // 打つコマンドだけが `元に戻す(U)` を書く。書いてあれば同じ操作なので 1 つにまとめる。
    if stage.can_step_back {
        match items.iter_mut().find(|a| a.key == STEP_BACK_OPTION) {
            Some(option) => option.key = format!("{STEP_BACK_OPTION}・Ctrl+Z"),
            None => items.push(Action::new("Ctrl+Z", "1 つ戻す")),
        }
    }

    // 文字を打っていれば、Enter は打った内容で確定する（空の Enter の意味ではない）。
    // 空の Enter と Esc がまとめて書かれていた（グリップ）なら、Esc の意味は残す。
    if typed {
        if let Some(e) = enter.take().filter(|e| e.key.contains("Esc")) {
            esc = Some(Action::new("Esc", e.text));
        }
        let key = if stage.click_confirms {
            "クリック・Enter"
        } else {
            "Enter"
        };
        enter = Some(Action::new(key, "入力を確定"));
    }
    let split_escape = |enter: &mut Option<Action>| {
        // 空の Enter と Esc がまとめて書かれていた（グリップの `空の Enter・Esc で取り消し`）なら、
        // Esc だけ意味が変わったので、まとまりから Esc を外す（Issue #106 の 2）。
        if let Some(e) = enter.as_mut().filter(|e| e.key.contains("Esc")) {
            e.key = without_escape(&e.key);
        }
    };
    if let Some(what) = stage.esc {
        esc = Some(Action::new("Esc", what));
        split_escape(&mut enter);
    }
    if typed && stage.escape_clears {
        esc = Some(Action::new("Esc", "入力を消す"));
        split_escape(&mut enter);
    }
    if stage.escape_restores {
        esc = Some(Action::new("Esc", "元の文字に戻す"));
        split_escape(&mut enter);
    }
    // 寸法入力: 実際のキー処理の結果どおりに、Enter・Esc の意味を変える。
    if let Some(d) = dim {
        if d.enter_confirms {
            // クリックも、固定した値と打った値に従う（側だけを使う段階は、クリックの意味を別に書く）。
            let is_same = pointing && !stage.takes_side;
            let key = if is_same {
                "クリック・Enter"
            } else {
                "Enter"
            };
            if is_same {
                items.retain(|a| a.key != "クリック");
            }
            enter = Some(Action::new(key, "この値で確定"));
        }
        if let Some(e) = d.esc {
            let what = match (e.locks, e.input) {
                (true, true) => "固定と入力を外す",
                (true, false) => "固定を外す",
                _ => "入力を消す",
            };
            esc = Some(Action::new("Esc", what));
            split_escape(&mut enter);
        }
    }
    items.extend(enter);
    items.extend(esc);

    let status = if pointing {
        status_items(assists)
    } else {
        Vec::new()
    };
    Actions {
        items,
        status,
        tip: (pointing && assists.beside_line).then(nearest_tip),
    }
}

impl Actions {
    /// `Enter` で起きることを、`text` に書き換える。
    pub fn tell_enter(&mut self, text: String) {
        if let Some(enter) = self.items.iter_mut().find(|a| a.key == "Enter") {
            enter.text = text;
        }
    }
}

/// 寸法入力の欄の操作（「数字 長さ」と `Tab`）。
fn dimension_items(d: DimHint) -> Vec<Action> {
    let name = |f| d.kind.name(f);
    let mut items = Vec::new();
    if let Some(field) = d.field {
        items.push(Action::new("数字", name(field)));
    }
    let tab = d.tab.map(|t| match t {
        DimTab::LockAndMove { locked, to } => format!("{}を固定して{}へ", name(locked), name(to)),
        DimTab::Lock(f) => format!("{}を固定", name(f)),
        DimTab::Move(to) => format!("{}の欄へ", name(to)),
    });
    items.extend(tab.map(|t| Action::new("Tab", t)));
    items
}

/// `空の Enter・Esc` のようなまとまったキーから `Esc` を外す（`空の Enter`）。
fn without_escape(key: &str) -> String {
    key.split('・')
        .filter(|part| !part.contains("Esc"))
        .collect::<Vec<_>>()
        .join("・")
}

/// 文字を打つ段階の案内。値（`「幅」の値`）は数値・式で打てることを添える。
fn text_to_type(name: &str) -> String {
    if name.ends_with("の既定値") {
        format!("{name}を打つ（数値・式・真偽・選択肢）")
    } else if name.ends_with("の値") {
        format!("{name}を打つ（数値・式）")
    } else {
        format!("{name}を打つ")
    }
}

/// 作図補助の状態（F3 / F9 / F8 / F10）。効く段階のものだけ。
fn status_items(a: Assists) -> Vec<Action> {
    let on_off = |on: bool| if on { "オン" } else { "オフ" };
    let mut status = Vec::new();
    if let Some(snap) = a.osnap {
        let state = match snap {
            SnapStatus::On => "図形スナップ オン",
            SnapStatus::Off => "図形スナップ オフ",
            SnapStatus::NoKinds => "図形スナップ 種類がすべてオフ",
        };
        status.push(Action::new("F3", state));
    }
    if a.grid {
        status.push(Action::new("F9", "グリッド オン"));
    }
    if let Some(t) = a.tracking {
        let shift = if t.shift { "（Shift の間）" } else { "" };
        status.push(Action::new(
            "F8",
            format!("直交 {}{shift}", on_off(t.ortho)),
        ));
        let polar = if t.polar && t.ortho {
            "極 オン（直交が優先）".to_owned()
        } else {
            format!("極 {}", on_off(t.polar))
        };
        status.push(Action::new("F10", polar));
    }
    status
}

/// 線を指しているのに吸い付いていないときの、線の上に入れる方法。打った後の表示（「最近点だけ」）と
/// OSNAP の一覧と同じ言葉を使う。
fn nearest_tip() -> Action {
    let nearest = SnapKind::Nearest;
    let word = AimChoice::Once(SnapOnce::Only(nearest)).word();
    Action::new(
        word,
        format!("と打つと、この線の上の{}に吸い付く", nearest.label()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(a: &Actions) -> Vec<String> {
        a.items.iter().map(|i| i.key.clone()).collect()
    }

    fn find<'a>(a: &'a Actions, key: &str) -> Option<&'a str> {
        a.items
            .iter()
            .find(|i| i.key == key)
            .map(|i| i.text.as_str())
    }

    const POINT: Stage = Stage {
        selecting: false,
        gripping: false,
        wants_entity: false,
        pointer_hints: &[],
        option_hints: &[],
        takes_side: false,
        has_base: true,
        borrows_base: false,
        can_step_back: false,
        click_confirms: false,
        settles_typed: true,
        escape_clears: true,
        escape_restores: false,
        words_become_text: false,
        esc: None,
    };

    const BOTH_ON: Assists = Assists {
        osnap: Some(SnapStatus::On),
        grid: false,
        beside_line: false,
        tracking: Some(Tracking {
            ortho: false,
            polar: true,
            shift: false,
        }),
    };

    /// 長さの欄で何も打っていない（ふだんの寸法入力）。
    const IDLE_DIM: DimHint = DimHint {
        kind: DimKind::LengthAngle,
        field: Some(Field::Length),
        tab: Some(DimTab::Move(Field::Angle)),
        enter_confirms: false,
        esc: None,
    };

    /// いまの値は、キーの並びに混ぜずに、値の名前に添える。
    #[test]
    fn the_present_value_goes_with_the_name_of_the_value() {
        let a = build(
            "許すすき間を指定（いま 5） [離れた 1 か所もつなぐ(F)=20] <Enter で終了>:",
            Stage {
                has_base: false,
                ..POINT
            },
            None,
            false,
            BOTH_ON,
        );
        assert_eq!(find(&a, "数字"), Some("許すすき間（いま 5）"));
        assert_eq!(find(&a, "F"), Some("離れた 1 か所もつなぐ=20"));
        assert_eq!(keys(&a), ["数字", "F", "Enter", "Esc"]);
    }

    /// LINE の 3 本目: クリック・寸法入力・座標・C 閉じる・U 元に戻す・Enter 終了・Esc 中断の順。
    #[test]
    fn line_next_point_with_dimension_input() {
        let a = build(
            "線分の次の点を指定 [閉じる(C)/元に戻す(U)] <Enter で終了>:",
            Stage {
                can_step_back: true,
                ..POINT
            },
            Some(IDLE_DIM),
            false,
            BOTH_ON,
        );
        assert_eq!(
            keys(&a),
            vec![
                "クリック",
                "数字",
                "Tab",
                "x,y",
                "@x,y",
                "C",
                "U・Ctrl+Z",
                "Enter",
                "Esc"
            ]
        );
        assert_eq!(find(&a, "数字"), Some("長さ"));
        assert_eq!(find(&a, "Tab"), Some("角度の欄へ"));
        assert_eq!(find(&a, "x,y"), Some("座標"));
        assert_eq!(find(&a, "@x,y"), Some("相対"));
        assert_eq!(find(&a, "C"), Some("閉じる"));
        assert_eq!(find(&a, "U・Ctrl+Z"), Some("元に戻す"));
        assert_eq!(find(&a, "Enter"), Some("終了"));
        assert_eq!(find(&a, "Esc"), Some("中断"));
        assert_eq!(
            a.status,
            vec![
                Action::new("F3", "図形スナップ オン"),
                Action::new("F8", "直交 オフ"),
                Action::new("F10", "極 オン"),
            ]
        );
    }

    /// 寸法入力: 渡されたキーの効き目どおりに Tab / Enter / Esc を書く。
    #[test]
    fn dimension_keys_follow_what_the_keys_do() {
        let prompt = "線分の次の点を指定 [元に戻す(U)] <Enter で終了>:";
        let typed = build(
            prompt,
            POINT,
            Some(DimHint {
                tab: Some(DimTab::LockAndMove {
                    locked: Field::Length,
                    to: Field::Angle,
                }),
                enter_confirms: true,
                esc: Some(EscClears {
                    locks: false,
                    input: true,
                }),
                ..IDLE_DIM
            }),
            true,
            BOTH_ON,
        );
        assert_eq!(find(&typed, "Tab"), Some("長さを固定して角度へ"));
        assert_eq!(find(&typed, "クリック・Enter"), Some("この値で確定"));
        assert_eq!(find(&typed, "クリック"), None, "位置は使わない");
        assert_eq!(find(&typed, "Esc"), Some("入力を消す"));

        let angle = build(
            prompt,
            POINT,
            Some(DimHint {
                field: Some(Field::Angle),
                tab: Some(DimTab::Move(Field::Length)),
                enter_confirms: true,
                esc: Some(EscClears {
                    locks: true,
                    input: false,
                }),
                ..IDLE_DIM
            }),
            false,
            BOTH_ON,
        );
        assert_eq!(find(&angle, "数字"), Some("角度"));
        assert_eq!(find(&angle, "Tab"), Some("長さの欄へ"));
        assert_eq!(find(&angle, "Esc"), Some("固定を外す"));

        // 座標を打ちかけ: 欄は消え、Tab は何もしない。Esc は入力を消し、Enter は打った内容で確定。
        let coords = build(
            prompt,
            POINT,
            Some(DimHint {
                field: None,
                tab: None,
                enter_confirms: false,
                esc: Some(EscClears {
                    locks: true,
                    input: true,
                }),
                ..IDLE_DIM
            }),
            true,
            BOTH_ON,
        );
        assert_eq!(find(&coords, "数字"), None);
        assert_eq!(find(&coords, "Tab"), None);
        assert_eq!(find(&coords, "Enter"), Some("入力を確定"));
        assert_eq!(find(&coords, "Esc"), Some("固定と入力を外す"));

        let radius = DimHint {
            kind: DimKind::Radius,
            tab: None,
            ..IDLE_DIM
        };
        let grip = Stage {
            gripping: true,
            ..POINT
        };
        let r = build(
            "** 四分点 ** 点を指定 (空の Enter・Esc で取り消し):",
            grip,
            Some(radius),
            false,
            BOTH_ON,
        );
        assert_eq!(find(&r, "数字"), Some("半径"));
        assert_eq!(find(&r, "Tab"), None);
        assert_eq!(find(&r, "クリック"), Some("移動先"));
        assert_eq!(find(&r, "空の Enter・Esc"), Some("取り消し"));
        assert_eq!(find(&r, "Esc"), None, "Esc は取り消しにまとめる");

        let locking = build(
            "** 四分点 ** 点を指定 (空の Enter・Esc で取り消し):",
            grip,
            Some(DimHint {
                tab: Some(DimTab::Lock(Field::Length)),
                ..radius
            }),
            true,
            BOTH_ON,
        );
        assert_eq!(find(&locking, "Tab"), Some("半径を固定"));
        assert_eq!(find(&locking, "Enter"), Some("入力を確定"));
        assert_eq!(
            find(&locking, "Esc"),
            Some("入力を消す"),
            "打っている間は、先に文字だけを消す"
        );
    }

    /// 戻る手があれば、プロンプトに `U` が無いコマンドでも `Ctrl+Z` を出す。無ければ出さない。
    #[test]
    fn step_back_is_offered_only_when_there_is_a_step() {
        let back = |prompt: &str, stage: Stage| {
            let with = Stage {
                can_step_back: true,
                ..stage
            };
            let a = build(prompt, with, None, false, BOTH_ON);
            let without = build(prompt, stage, None, false, BOTH_ON);
            assert!(
                !keys(&without).iter().any(|k| k.contains("Ctrl+Z")),
                "戻る手が無ければ出さない: {prompt}"
            );
            // 最後の 2 つ（Enter・Esc）の前に入る。
            let at = keys(&a).iter().position(|k| k == "Ctrl+Z");
            assert_eq!(find(&a, "Ctrl+Z"), Some("1 つ戻す"), "{prompt}");
            (at, a.items.len())
        };
        let selecting = Stage {
            selecting: true,
            ..Stage::default()
        };
        assert_eq!(
            back("オブジェクトを選択 (Enter で確定):", selecting),
            (Some(5), 8),
            "Ctrl+A の後、Enter の前"
        );
        let (at, len) = back("目的点を指定:", POINT);
        assert_eq!(at, Some(len - 2), "Esc の前");
        back("「幅」の値を入力 <R でリセット>:", Stage::default());
        back(
            "元のオブジェクトを消去しますか? [はい(Y)/いいえ(N)] <N>:",
            POINT,
        );
    }

    #[test]
    fn escape_is_taken_out_of_a_combined_key() {
        assert_eq!(without_escape("空の Enter・Esc"), "空の Enter");
        assert_eq!(without_escape("Enter"), "Enter");
    }

    #[test]
    fn selection_stage() {
        let a = build(
            "オブジェクトを選択 (Enter で確定):",
            Stage {
                selecting: true,
                ..Stage::default()
            },
            None,
            false,
            BOTH_ON,
        );
        assert_eq!(
            keys(&a),
            vec![
                "クリック",
                "左→右ドラッグ",
                "右→左ドラッグ",
                "Shift+クリック",
                "Ctrl+A",
                "Enter",
                "Esc"
            ]
        );
        assert!(a.status.is_empty(), "選択では作図補助は効かない");
    }

    #[test]
    fn picking_an_entity_with_an_option() {
        let a = build(
            "1 本目の線をクリック [半径(R)=10/ポリライン全体(P)] <Enter で終了>:",
            Stage {
                wants_entity: true,
                ..Stage::default()
            },
            None,
            false,
            BOTH_ON,
        );
        assert_eq!(keys(&a), vec!["クリック", "R", "P", "Enter", "Esc"]);
        assert_eq!(find(&a, "R"), Some("半径=10"), "使われる値も出る");
        assert!(a.status.is_empty(), "図形を指す段階ではスナップは効かない");
    }

    #[test]
    fn values_can_be_clicked_only_with_a_base() {
        let with = build("円の半径を指定 [直径(D)]:", POINT, None, false, BOTH_ON);
        assert_eq!(keys(&with), vec!["数字", "クリック", "D", "Esc"]);
        assert_eq!(find(&with, "数字"), Some("円の半径"));
        assert!(
            !with.status.is_empty(),
            "クリックで指せるなら作図補助が効く"
        );

        let without = build("半径を指定:", Stage::default(), None, false, BOTH_ON);
        assert_eq!(keys(&without), vec!["数字", "Esc"]);
        assert!(without.status.is_empty());
    }

    #[test]
    fn text_and_choice() {
        let name = build(
            "グループ名を入力 <Enter で既定名>:",
            Stage::default(),
            None,
            false,
            Assists::default(),
        );
        assert_eq!(keys(&name), vec!["", "Enter", "Esc"]);
        assert_eq!(find(&name, ""), Some("グループ名を打つ"));
        let typed_name = build(
            "グループ名を入力 <Enter で既定名>:",
            Stage::default(),
            None,
            true,
            Assists::default(),
        );
        assert_eq!(
            find(&typed_name, "Enter"),
            Some("入力を確定"),
            "打ったら既定名ではない"
        );
        assert_eq!(find(&name, "Enter"), Some("既定名"));

        let yn = build(
            "元のオブジェクトを消去しますか? [はい(Y)/いいえ(N)] <N>:",
            Stage::default(),
            None,
            false,
            BOTH_ON,
        );
        assert_eq!(keys(&yn), vec!["Y", "N", "Enter", "Esc"]);
        assert_eq!(find(&yn, "Enter"), Some("N（既定）"));
        assert!(yn.status.is_empty());

        let pset = build(
            "「幅」の値を入力 <R でリセット>:\n\u{3000}900",
            Stage::default(),
            None,
            false,
            Assists::default(),
        );
        assert_eq!(keys(&pset), vec!["", "R", "Enter", "Esc"]);
        assert_eq!(find(&pset, ""), Some("「幅」の値を打つ（数値・式）"));
    }

    /// 相対座標は、直前の点があるときだけ出す（無ければ「直前の点がない」と断られる。Issue #140）。
    #[test]
    fn relative_coordinates_need_a_previous_point() {
        let of = |stage| build("挿入位置を指定:", stage, None, false, BOTH_ON);
        assert_eq!(keys(&of(Stage::default())), vec!["クリック", "x,y", "Esc"]);
        assert_eq!(keys(&of(POINT)), vec!["クリック", "x,y", "@x,y", "Esc"]);
        let borrowing = of(Stage {
            borrows_base: true,
            ..Stage::default()
        });
        assert_eq!(find(&borrowing, "@x,y"), Some("前の点から"));
    }

    /// 最近点の案内は、打つものと起きることを 1 つの文で書き、打った後の表示と同じ言葉を使う。点を指す段階だけ。
    #[test]
    fn the_nearest_tip_reads_as_a_sentence() {
        let beside = Assists {
            beside_line: true,
            ..Assists::default()
        };
        let of = |prompt| build(prompt, Stage::default(), None, false, beside).tip;
        let tip = of("線分の始点を指定:").expect("点の段階");
        assert_eq!(
            format!("{} {}", tip.key, tip.text),
            "NEA と打つと、この線の上の最近点に吸い付く"
        );
        assert!(tip.text.contains(SnapKind::Nearest.label()));
        assert_eq!(of("名前を入力:"), None);
    }

    /// 2 行目の作図補助: 実際に効いている状態に合わせる（Shift の一時反転・直交の優先）。
    #[test]
    fn assists_reflect_what_is_in_effect() {
        let shift = Assists {
            osnap: Some(SnapStatus::Off),
            grid: true,
            beside_line: false,
            tracking: Some(Tracking {
                ortho: true,
                polar: true,
                shift: true,
            }),
        };
        let a = build("基点を指定:", POINT, None, false, shift);
        assert_eq!(
            a.status,
            vec![
                Action::new("F3", "図形スナップ オフ"),
                Action::new("F9", "グリッド オン"),
                Action::new("F8", "直交 オン（Shift の間）"),
                Action::new("F10", "極 オン（直交が優先）"),
            ]
        );

        // 基準点が無い点（直交・極が効かない）ではスナップだけ。
        let first = build(
            "線分の始点を指定:",
            Stage::default(),
            None,
            false,
            Assists {
                osnap: Some(SnapStatus::On),
                grid: false,
                beside_line: false,
                tracking: None,
            },
        );
        assert_eq!(first.status, vec![Action::new("F3", "図形スナップ オン")]);
        assert_eq!(first.tip, None);

        let no_kinds = Assists {
            osnap: Some(SnapStatus::NoKinds),
            grid: false,
            beside_line: false,
            tracking: None,
        };
        let a = build("基点を指定:", POINT, None, false, no_kinds);
        assert_eq!(
            a.status,
            vec![Action::new("F3", "図形スナップ 種類がすべてオフ")]
        );
    }

    #[test]
    fn notes_are_kept() {
        let a = build(
            "目的点を指定 <Enter で終了> (複写 2 個):",
            POINT,
            None,
            false,
            BOTH_ON,
        );
        assert_eq!(
            keys(&a),
            vec!["クリック", "x,y", "@x,y", "", "Enter", "Esc"]
        );
        assert_eq!(find(&a, ""), Some("複写 2 個"));
    }
}
