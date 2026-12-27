//! キーボードのショートカットの表（Issue #116、ADR-0052）。
//!
//! **キーの判定と、画面に出すキーの名前を、どちらもここから作る。** 判定する側（コマンドライン・
//! ファイル操作・アプリ）はここの定数で比べ、見せる側（リボンの説明・右クリックのメニュー・
//! ステータスバー）は [`label`] / [`command_label`] で文字にする。別々に書くと、キーを変えたときに
//! 説明だけが古いまま残る。`docs/MANUAL.md` の「キーの一覧」とコマンドの説明文は文章なので、
//! このモジュールのテストが読んで照合する。
//!
//! `Enter`・`Space`・`Esc`・`Tab`・矢印は入れない。入力の段階で意味が変わるキーで、1 つの操作に
//! 対応しない（`cmdline` が直接扱う）。一覧の窓に出すぶんは [`BASICS`] に書く。

use egui::{Key, KeyboardShortcut, ModifierNames, Modifiers};

const fn plain(key: Key) -> KeyboardShortcut {
    KeyboardShortcut::new(Modifiers::NONE, key)
}

const fn ctrl(key: Key) -> KeyboardShortcut {
    KeyboardShortcut::new(Modifiers::CTRL, key)
}

const fn ctrl_shift(key: Key) -> KeyboardShortcut {
    KeyboardShortcut::new(Modifiers::CTRL.plus(Modifiers::SHIFT), key)
}

// 作図補助と動的入力の切り替え（AutoCAD と同じキー）。打って使うコマンドは無く、ステータスバーでも押せる。

/// オブジェクトスナップの切り替え。
pub const OSNAP: KeyboardShortcut = plain(Key::F3);
/// 直交モードの切り替え。
pub const ORTHO: KeyboardShortcut = plain(Key::F8);
/// グリッドの表示の切り替え。
pub const GRID: KeyboardShortcut = plain(Key::F7);
/// グリッドへの吸い付きの切り替え。
pub const GRID_SNAP: KeyboardShortcut = plain(Key::F9);
/// 極トラッキングの切り替え。
pub const POLAR: KeyboardShortcut = plain(Key::F10);
/// 動的入力（カーソル横の入力欄）の切り替え。
pub const DYNAMIC_INPUT: KeyboardShortcut = plain(Key::F12);

/// コマンドとキーの一覧（`HELP` と同じ窓）。
pub const HELP: KeyboardShortcut = plain(Key::F1);
/// 履歴を全部見る窓の開け閉め（AutoCAD と同じキー）。
pub const FULL_HISTORY: KeyboardShortcut = plain(Key::F2);

/// 切り替えのキーと、すること。上の定数を足したら、ここにも足す（一覧の窓に出る）。
pub const SWITCHES: &[(KeyboardShortcut, &str)] = &[
    (HELP, "コマンドとキーの一覧"),
    (FULL_HISTORY, "画面下の履歴を全部見る・閉じる"),
    (OSNAP, "オブジェクトスナップ（端点などに吸い付く）"),
    (GRID, "グリッドの表示"),
    (ORTHO, "直交モード（水平・垂直にそろえる）"),
    (GRID_SNAP, "グリッドに吸い付く"),
    (POLAR, "極トラッキング（15° 刻みに吸い付く）"),
    (DYNAMIC_INPUT, "動的入力（カーソル横の入力欄）"),
];

/// 入力の段階で意味が変わり、上の表に入れないキーと、すること。2 つ以上は ` / ` でつなぐ。
pub const BASICS: &[(&str, &str)] = &[
    (
        "Enter / Space",
        "決める・終える。何もしていなければ、直前のコマンドをもう一度",
    ),
    ("Esc", "やめる・選択を外す"),
    ("↑ / ↓", "打ちかけの名前に合うコマンドを選ぶ"),
    (
        "Tab",
        "名前の残りを入れる。長さ・角度の欄では、値を固定して次の欄へ",
    ),
    ("Shift", "押している間だけ、直交モードを反転する"),
    (
        "Shift+右クリック",
        "点を聞かれている間に、選択肢とスナップの種類を選ぶ。選択肢は画面下でも押せる",
    ),
];

/// コマンドと同じことをするキー。（`tools::COMMANDS` の正式名、キー）。
///
/// キーが 2 つ以上あるものは、先頭を主なキーとしてメニューに出す。
const COMMANDS: &[(&str, &[KeyboardShortcut])] = &[
    ("UNDO", &[ctrl(Key::Z)]),
    ("REDO", &[ctrl(Key::Y), ctrl_shift(Key::Z)]),
    ("ERASE", &[plain(Key::Delete)]),
    ("SELECTALL", &[ctrl(Key::A)]),
    ("COPYCLIP", &[ctrl(Key::C)]),
    ("COPYBASE", &[ctrl_shift(Key::C)]),
    ("CUTCLIP", &[ctrl(Key::X)]),
    ("PASTECLIP", &[ctrl(Key::V)]),
    ("PROPERTIES", &[ctrl(Key::Num1)]),
    ("NEW", &[ctrl(Key::N)]),
    ("OPEN", &[ctrl(Key::O)]),
    ("SAVE", &[ctrl(Key::S)]),
    ("SAVEAS", &[ctrl_shift(Key::S)]),
    ("PRINT", &[ctrl(Key::P)]),
    ("QUIT", &[ctrl(Key::Q)]),
];

/// コマンドのキー。無ければ空。
#[must_use]
pub fn of(command: &str) -> &'static [KeyboardShortcut] {
    COMMANDS
        .iter()
        .find(|(name, _)| *name == command)
        .map_or(&[], |(_, keys)| *keys)
}

/// 画面に出すキーの名前（`Ctrl+Shift+Z`・`F3`・`Delete`）。
#[must_use]
pub fn label(shortcut: &KeyboardShortcut) -> String {
    shortcut.format(&ModifierNames::NAMES, false)
}

/// コマンドの主なキー（表の先頭）の名前。無ければ `None`。
#[must_use]
pub fn main_label(command: &str) -> Option<String> {
    of(command).first().map(label)
}

/// コマンドのキーの名前。2 つ以上あれば ` / ` でつなぐ。無ければ `None`。
#[must_use]
pub fn command_label(command: &str) -> Option<String> {
    let labels: Vec<String> = of(command).iter().map(label).collect();
    (!labels.is_empty()).then(|| labels.join(" / "))
}

/// 表の全キー（切り替えとコマンド）。
#[cfg(test)]
pub fn all() -> Vec<KeyboardShortcut> {
    SWITCHES
        .iter()
        .map(|(key, _)| *key)
        .chain(COMMANDS.iter().flat_map(|(_, keys)| keys.iter().copied()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmdline::command_help;
    use crate::tools;

    #[test]
    fn labels_are_written_the_usual_way() {
        assert_eq!(label(&OSNAP), "F3");
        assert_eq!(command_label("UNDO").as_deref(), Some("Ctrl+Z"));
        assert_eq!(
            command_label("REDO").as_deref(),
            Some("Ctrl+Y / Ctrl+Shift+Z")
        );
        assert_eq!(command_label("ERASE").as_deref(), Some("Delete"));
        assert_eq!(command_label("PROPERTIES").as_deref(), Some("Ctrl+1"));
        assert_eq!(command_label("LINE"), None);
    }

    /// 切り替えのキーの定数が、全部 [`SWITCHES`] に入っていること（入れ忘れると一覧の窓に出ない）。
    #[test]
    fn every_switch_is_in_the_table() {
        let source = include_str!("shortcuts.rs");
        let defined = source
            .lines()
            .filter(|l| l.starts_with("pub const ") && l.contains(": KeyboardShortcut ="))
            .count();
        assert_eq!(defined, SWITCHES.len());
    }

    /// 同じキーを 2 つの操作に割り当てない。
    #[test]
    fn no_key_is_used_twice() {
        let mut seen = std::collections::BTreeSet::new();
        for k in all() {
            assert!(seen.insert(label(&k)), "{} が重複している", label(&k));
        }
    }

    /// 表の名前がすべて実在するコマンドの正式名であること（打ち間違えると黙って使われない）。
    #[test]
    fn commands_in_the_table_exist() {
        for (name, keys) in COMMANDS {
            assert!(
                tools::lookup(name).is_some_and(|c| c.name == *name),
                "{name} というコマンドは無い"
            );
            assert!(!keys.is_empty(), "{name}");
        }
    }

    /// `docs/MANUAL.md` の「キーの一覧」に、表のキーがちょうど全部載っていること。
    #[test]
    fn the_manual_lists_the_same_keys() {
        let manual = include_str!("../../../docs/MANUAL.md");
        let section = manual
            .split("\n### キーの一覧\n")
            .nth(1)
            .and_then(|rest| rest.split("\n#").next())
            .expect("「キーの一覧」の節がある");
        let basics: Vec<&str> = BASICS.iter().flat_map(|(k, _)| k.split(" / ")).collect();
        for key in &basics {
            assert!(section.contains(&format!("`{key}`")), "{key}");
        }
        // 1 列目の `…` がキー。
        let mut written: Vec<&str> = section
            .lines()
            .filter(|line| line.starts_with('|'))
            .filter_map(|row| row.split('|').nth(1))
            .flat_map(|cell| cell.split('`').skip(1).step_by(2))
            .filter(|key| !basics.contains(key))
            .collect();
        let mut expected: Vec<String> = all().iter().map(label).collect();
        written.sort_unstable();
        expected.sort_unstable();
        assert_eq!(written, expected);
    }

    /// 候補のヒントの説明文（`command_help`）に書いたキーが、表と合っていること。
    /// キーのあるコマンドには主なキーを「… でも」と書き、無いコマンドには書かない。
    #[test]
    fn command_help_mentions_the_same_keys() {
        for spec in tools::COMMANDS {
            let text = command_help::description(spec.name).unwrap_or_default();
            match main_label(spec.name) {
                None => assert!(!text.contains("Ctrl+"), "{}: {text}", spec.name),
                Some(key) => assert!(
                    text.contains(&format!("{key} でも")),
                    "{}: {key} が書いていない: {text}",
                    spec.name
                ),
            }
        }
    }
}
