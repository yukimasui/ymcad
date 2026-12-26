//! リボンの割り当て表（タブ → グループ → コマンド名）。
//!
//! # `CommandSpec` に書き足さず、ここに別の表として持つ理由
//!
//! コマンド表（ADR-0016）は**コマンドの定義**（名前・エイリアス・説明・実体）で、
//! どのタブのどのグループに置くかは**画面の都合**。`CommandSpec` にタブ情報を持たせると、
//! 並びや見た目を変えるたびにコマンド表に触ることになり、コマンドを足す別の作業と衝突する。
//!
//! 代わりに、表の食い違いをテストで機械的に検出する
//! （[`tests::every_command_is_placed_exactly_once_or_excluded`] ほか）。
//! コマンドを足してリボンに置き忘れると、そのテストが落ちて気づける。
//!
//! 割り当てと理由は ADR-0037。

/// タブ 1 枚。
#[derive(Debug)]
pub struct TabSpec {
    /// タブの見出し。
    pub title: &'static str,
    /// 左から順のグループ。
    pub groups: &'static [GroupSpec],
}

/// グループ 1 つ（枠とグループ名で囲まれたボタンのまとまり）。
#[derive(Debug)]
pub struct GroupSpec {
    /// グループ名（ボタンの下に出す）。
    pub title: &'static str,
    /// 左から順のコマンド名。`tools::COMMANDS` の正式名で書く（エイリアスは不可）。
    pub commands: &'static [&'static str],
    /// 幅が足りないとき、小さなボタンにして積んでよいか。
    pub stacks: bool,
}

/// ボタンの ▾（と右クリック）で開くメニュー。似たコマンドと、コマンドの始め方の種類を入れる（ADR-0091）。
///
/// ホームは幅 1280px でもう一杯で、ボタンを足すと横に送らないと届かないものが出る。使う回数の少ない
/// ものは、したいことの近いボタンの中に置く。
#[derive(Debug)]
pub struct MenuSpec {
    /// メニューの付くボタン。
    pub button: &'static str,
    pub items: &'static [MenuItem],
}

/// メニューの 1 行。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuItem {
    /// 別のコマンド。
    Command {
        name: &'static str,
        label: &'static str,
    },
    /// `command` を始めて、すぐに選択肢を 1 つ選ぶ。`key` は打つ字で、空なら `Enter`。
    Way {
        command: &'static str,
        label: &'static str,
        key: &'static str,
    },
}

/// 全部のメニュー。
pub static MENUS: &[MenuSpec] = &[
    MenuSpec {
        button: "CIRCLE",
        items: &[
            way("CIRCLE", "2 点（直径の両端）", "2P"),
            way("CIRCLE", "3 点", "3P"),
            way("CIRCLE", "接点 2 つと半径", "TTR"),
            way("CIRCLE", "接点 3 つ", "TTT"),
        ],
    },
    MenuSpec {
        button: "ARC",
        items: &[
            way("ARC", "中心から", "C"),
            way("ARC", "両端から", "E"),
            way("ARC", "直前の線から続ける", ""),
        ],
    },
    MenuSpec {
        button: "RECTANGLE",
        items: &[command("POLYGON", "正多角形")],
    },
    MenuSpec {
        button: "MOVE",
        items: &[command("ALIGN", "相手の位置と向きに合わせる")],
    },
    MenuSpec {
        button: "COPY",
        items: &[
            command("ARRAY", "等間隔に並べる"),
            way("ARRAY", "円形に並べる", "P"),
        ],
    },
    MenuSpec {
        button: "TRIM",
        items: &[command("BREAK", "2 点の間を消す")],
    },
    MenuSpec {
        button: "EXTEND",
        items: &[command("LENGTHEN", "長さを変える")],
    },
    MenuSpec {
        button: "PROPERTIES",
        items: &[command("MATCHPROP", "見た目を写す")],
    },
    MenuSpec {
        button: "EXPLODE",
        items: &[command("JOIN", "1 本につなぐ")],
    },
];

const fn way(command: &'static str, label: &'static str, key: &'static str) -> MenuItem {
    MenuItem::Way {
        command,
        label,
        key,
    }
}

const fn command(name: &'static str, label: &'static str) -> MenuItem {
    MenuItem::Command { name, label }
}

impl MenuSpec {
    /// メニューに入っているコマンド。
    pub fn commands(&self) -> impl Iterator<Item = &'static str> {
        self.items.iter().filter_map(|item| match item {
            MenuItem::Command { name, .. } => Some(*name),
            MenuItem::Way { .. } => None,
        })
    }
}

/// そのボタンのメニュー。
#[must_use]
pub fn menu_of(button: &str) -> Option<&'static MenuSpec> {
    MENUS.iter().find(|m| m.button == button)
}

/// リボンの全タブ。起動時は先頭（ホーム）を開く。
///
/// 日常の作図・修正・グループ・レイヤは全部「ホーム」に置く。線を引いてすぐトリムするような
/// 日常操作でタブを切り替えさせないため（Issue #26 の「世間の不満」）。
/// UNDO / REDO / SAVE はタブには置かず、タブの行の右端に常に出す（[`QUICK_ACCESS`]）。
pub static TABS: &[TabSpec] = &[
    TabSpec {
        title: "ホーム",
        groups: &[
            GroupSpec {
                title: "作図",
                commands: &["LINE", "POLYLINE", "CIRCLE", "ARC", "RECTANGLE", "XLINE"],
                stacks: false,
            },
            GroupSpec {
                title: "修正",
                commands: &[
                    "ERASE", "MOVE", "COPY", "STRETCH", "ROTATE", "SCALE", "MIRROR", "TRIM",
                    "EXTEND", "FILLET", "CHAMFER", "OFFSET",
                ],
                stacks: false,
            },
            GroupSpec {
                title: "注釈",
                commands: &["TEXT", "DIM", "HATCH"],
                stacks: true,
            },
            // 使う回数が少ないので後ろに置く。注釈から後ろは、幅が足りなければ小さなボタンにして積む。レイヤの
            // 切り替えはタブの行にもある（`layer_box.rs`）。
            // Ctrl+A を知らなくても見つけられるように、SELECTALL も置く（ADR-0044）。
            GroupSpec {
                title: "パネル・選択",
                commands: &["LAYER", "PROPERTIES", "SELECTALL"],
                stacks: true,
            },
            GroupSpec {
                title: "計測",
                commands: &["DIST", "AREA", "LIST"],
                stacks: true,
            },
            GroupSpec {
                title: "グループ・分解",
                commands: &["GROUP", "UNGROUP", "EXPLODE"],
                stacks: true,
            },
        ],
    },
    TabSpec {
        title: "コンポーネント",
        groups: &[
            GroupSpec {
                title: "定義・編集",
                commands: &["COMPONENT", "REDEFINE", "EDITCOMP", "ENDCOMP"],
                stacks: false,
            },
            GroupSpec {
                title: "配置",
                commands: &["INSERT"],
                stacks: false,
            },
            GroupSpec {
                title: "パラメータ",
                commands: &["PARAM", "BIND", "PSET"],
                stacks: false,
            },
            GroupSpec {
                title: "一覧",
                commands: &["COMPONENTS"],
                stacks: false,
            },
        ],
    },
    TabSpec {
        title: "表示・ファイル",
        groups: &[
            GroupSpec {
                title: "表示",
                commands: &["ZOOM"],
                stacks: false,
            },
            GroupSpec {
                title: "ファイル",
                commands: &["NEW", "OPEN", "SAVEAS", "PRINT", "EXPORT"],
                stacks: false,
            },
        ],
    },
];

/// タブの行の右端に**どのタブを開いていても**出すボタン（AutoCAD のクイックアクセス
/// ツールバーに当たる）。左から順。
///
/// どのタブでも要るもの。キー（`Ctrl+Z` など）を知らなくても押せるように、いつも見えている所に置く。
/// ここに置いたコマンドはタブには置かない（1 つのコマンドの置き場所は 1 つ。網羅のテスト）。
pub static QUICK_ACCESS: &[&str] = &["UNDO", "REDO", "SAVE"];

/// リボンに**わざと出さない**コマンド。
///
/// - `QUIT` … 押し間違えるとアプリが閉じかける（未保存なら確認が出るが、保存済みなら
///   そのまま閉じる）。ウィンドウの ✕ と、打って使う `QUIT` で足りる
/// - `TEXTEDIT` … 直したい文字をダブルクリックするほうが早い。ボタンは押してから文字を指すことになる
/// - `COPYCLIP` など、クリップボードのもの … どのアプリでも同じキーと、右クリックのメニューで足りる
/// - `DIMLINEAR` など、種類を決めて始める寸法 … `DIM` が指したもので見分ける。打ち慣れた人のための名前
/// - `PAN` … 中ボタンのドラッグのほうが早い
/// - `ID` … ステータスバーにも座標が出ている
/// - `HELP` … どのタブでも出る「?」を、タブの行の右端に置く（`Ribbon::show`）
/// - `SELECTSIMILAR` … 見本の図形の右クリックのメニューにある
/// - `LAYISO` など、図形のレイヤの操作 … レイヤの欄の一覧の下（`layer_box.rs`）と、右クリックのメニューにある
// 本体からは参照しない。網羅のテストが「わざと出さない」ことを確かめるための表。
#[cfg_attr(not(test), allow(dead_code))]
pub static EXCLUDED: &[&str] = &[
    "QUIT",
    "TEXTEDIT",
    "DIMLINEAR",
    "DIMALIGNED",
    "DIMRADIUS",
    "DIMDIAMETER",
    "DIMANGULAR",
    "PAN",
    "ID",
    "HELP",
    "SELECTSIMILAR",
    "COPYCLIP",
    "COPYBASE",
    "CUTCLIP",
    "PASTECLIP",
    "PASTEORIG",
    "LAYISO",
    "LAYOFF",
    "LAYON",
    "LAYMCUR",
    "LAYLCK",
    "LAYULK",
];

/// リボンに置いた全コマンド名を、タブ → グループ → ボタン → クイックアクセス → メニューの順に返す（テスト用）。
#[cfg(test)]
pub fn placed_commands() -> impl Iterator<Item = &'static str> {
    TABS.iter()
        .flat_map(|t| t.groups.iter())
        .flat_map(|g| g.commands.iter().copied())
        .chain(QUICK_ACCESS.iter().copied())
        .chain(MENUS.iter().flat_map(MenuSpec::commands))
}

/// そのコマンドが置かれているタブの添字。メニューの中のものは、メニューの付くボタンのタブ。クイックアクセスや
/// 除外のものは `None`。
#[must_use]
pub fn tab_of(name: &str) -> Option<usize> {
    let menu = MENUS.iter().find(|m| m.commands().any(|c| c == name));
    let button = menu.map_or(name, |m| m.button);
    TABS.iter()
        .position(|t| t.groups.iter().any(|g| g.commands.contains(&button)))
}

/// リボンのどこにあるか（`ホーム → 修正 → TRIM（右下の三角）`）。置いていなければ `None`。
#[must_use]
pub fn place_of(name: &str) -> Option<String> {
    if QUICK_ACCESS.contains(&name) {
        return Some("タブの右隣".to_owned());
    }
    let menu = MENUS.iter().find(|m| m.commands().any(|c| c == name));
    let button = menu.map_or(name, |m| m.button);
    let mut groups = TABS
        .iter()
        .flat_map(|t| t.groups.iter().map(move |g| (t, g)));
    let (tab, group) = groups.find(|(_, g)| g.commands.contains(&button))?;
    let mark = menu.map_or("", |_| "（右下の三角）");
    Some(format!("{} → {} → {button}{mark}", tab.title, group.title))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::tools::COMMANDS;

    /// 名前ごとに「リボン（タブとクイックアクセスの合計）に置いた回数」と
    /// 「除外リストに入れた回数」を数える。
    fn counts() -> BTreeMap<&'static str, (usize, usize)> {
        let mut map: BTreeMap<&'static str, (usize, usize)> = BTreeMap::new();
        for name in placed_commands() {
            map.entry(name).or_default().0 += 1;
        }
        for name in EXCLUDED {
            map.entry(name).or_default().1 += 1;
        }
        map
    }

    /// コマンド表の全コマンドが「リボン（タブかクイックアクセスのどちらか）にちょうど 1 回」か
    /// 「除外リストにちょうど 1 回」のどちらか一方に入っていること。
    /// コマンドを足して置き忘れるとここで落ちる。クイックアクセスに置いたものをタブにも
    /// 置くと 2 回になって落ちる（置き場所は 1 つ）。
    #[test]
    fn every_command_is_placed_exactly_once_or_excluded() {
        let counts = counts();
        for spec in COMMANDS {
            let (placed, excluded) = counts.get(spec.name).copied().unwrap_or_default();
            assert!(
                (placed, excluded) == (1, 0) || (placed, excluded) == (0, 1),
                "{} がリボンに {placed} 回、除外リストに {excluded} 回ある。\
                 どちらかに 1 回だけ入れること（ribbon/layout.rs）",
                spec.name
            );
        }
    }

    /// 割り当て表と除外リストに、コマンド表に無い名前（打ち間違い・エイリアス・
    /// 消したコマンド）が無いこと。
    #[test]
    fn no_unknown_names_in_the_ribbon_tables() {
        for name in counts().keys() {
            assert!(
                COMMANDS.iter().any(|c| c.name == *name),
                "{name} はコマンド表の正式名ではない（エイリアスや消したコマンドを書いていないか）"
            );
        }
    }

    /// タブ名・グループ名が空でなく、タブの中でグループ名が重複せず、空のグループが無いこと。
    #[test]
    fn tabs_and_groups_are_well_formed() {
        assert!(!TABS.is_empty());
        for tab in TABS {
            assert!(!tab.title.is_empty());
            assert!(!tab.groups.is_empty(), "{} にグループが無い", tab.title);
            let mut seen = std::collections::BTreeSet::new();
            for g in tab.groups {
                assert!(!g.title.is_empty());
                assert!(
                    seen.insert(g.title),
                    "{} でグループ名が重複: {}",
                    tab.title,
                    g.title
                );
                assert!(!g.commands.is_empty(), "{} が空", g.title);
            }
        }
    }

    /// 起動時に開く先頭タブはホームで、日常の作図・修正・レイヤが全部そこにあること。
    /// UNDO / REDO / SAVE はタブではなくクイックアクセス（どのタブでも押せる）。
    #[test]
    fn home_tab_comes_first_and_holds_daily_commands() {
        let home = &TABS[0];
        assert_eq!(home.title, "ホーム");
        let names: Vec<_> = home.groups.iter().flat_map(|g| g.commands).collect();
        for daily in ["LINE", "CIRCLE", "MOVE", "COPY", "TRIM", "FILLET", "LAYER"] {
            assert!(names.contains(&&daily), "{daily} がホームに無い");
        }
        for anywhere in ["UNDO", "REDO", "SAVE"] {
            assert!(QUICK_ACCESS.contains(&anywhere), "{anywhere}");
            assert_eq!(tab_of(anywhere), None, "{anywhere} はタブに置かない");
        }
        assert_eq!(tab_of("LINE"), Some(0));
        assert_eq!(tab_of("INSERT"), Some(1));
        assert_eq!(tab_of("POLYGON"), Some(0), "メニューの中");
        assert_eq!(tab_of("QUIT"), None);
        let place = |name| place_of(name).unwrap_or_default();
        assert_eq!(place("MOVE"), "ホーム → 修正 → MOVE");
        assert_eq!(place("BREAK"), "ホーム → 修正 → TRIM（右下の三角）");
        assert_eq!(place("UNDO"), "タブの右隣");
        assert_eq!(place("QUIT"), "");
    }

    /// メニューは、タブにあるボタンに 1 つずつ付き、空でないこと。
    #[test]
    fn menus_belong_to_a_button_on_a_tab() {
        let mut seen = std::collections::BTreeSet::new();
        for menu in MENUS {
            assert!(tab_of(menu.button).is_some(), "{}", menu.button);
            assert!(menu_of(menu.button).is_some_and(|m| !m.items.is_empty()));
            assert!(seen.insert(menu.button), "{} が 2 つある", menu.button);
        }
    }
}
