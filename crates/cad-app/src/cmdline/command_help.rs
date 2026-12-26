//! コマンドの説明（Issue #27）。候補で `Enter` に実行される行のそばに出すヒントの中身。
//!
//! # `CommandSpec` に書き足さない理由（ADR-0048）
//!
//! 候補の一覧に出す一行説明（`CommandSpec::summary`）とは別に、もう少し詳しい説明を
//! **コマンド名をキーにした別の表**に置く。コマンド表（`tools/mod.rs`）はリボン（#26）や
//! ほかの機能も触るので、説明の追加・推敲のたびに同じファイルで衝突しないようにする。
//! 表が離れていても漏れないように、全コマンドに説明があること・余分な名前が無いことを
//! テストで検査する。
//!
//! # 書き方
//!
//! - 1 行目は何をするか（`summary` より少し詳しく）
//! - 2 行目は操作の流れ（`→` でつなぐ）とオプションのキー。キーは先に書いて目で拾いやすくする
//! - 行は `\n` で分ける。1 行は全角 30 文字ぶんまで（半角は 0.5 と数える）。ヒントの枠の幅には
//!   上限（`cmdline/mod.rs` の `HINT_AREA`）があり、超えると `（Y / N）` のような
//!   切れ目で折り返されて読みにくい。テストで検査する
//! - 流れとキーの区切りは ` · `。全角スペースだけだと、等幅でない文字では「尺度 C」と続けて
//!   読めてしまう（PR #100 の操作レビュー）。全角スペースが無いことをテストで検査する

/// 1 項目 = (コマンド名, 説明)。並びは `COMMANDS` と同じにしてある（意味は無い）。
static HELP: &[(&str, &str)] = &[
    (
        "LINE",
        "連続した線分を引く\n始点 → 次の点 → … · Enter で終了 / C で閉じる",
    ),
    (
        "CIRCLE",
        "円を描く\n中心 → 半径 · D で直径を指定 / 2P で直径の両端 2 点",
    ),
    ("ARC", "3 点を通る円弧を描く\n始点 → 通過点 → 終点"),
    (
        "RECTANGLE",
        "辺が水平・垂直の矩形を 1 本の閉じたポリラインで描く\n1 つ目の角 → 対角の角 · F で角丸の半径（次回も使われる）",
    ),
    (
        "POLYLINE",
        "線分と円弧をつないだ 1 本のポリラインを描く\n始点 → 次の点 → … → Enter · A 円弧 / L 線分 / C 閉じる",
    ),
    (
        "XLINE",
        "両方向に無限に伸びる作図線を引く\n2 点 / H 水平 · V 垂直 · A 角度 · O オフセット",
    ),
    (
        "TEXT",
        "文字を書く（その場で打つ。何行でも、何か所でも）\n位置 → 打つ → Enter → 次の位置 · H 高さ / R 角度",
    ),
    (
        "TEXTEDIT",
        "書いた文字を打ち直す（文字のダブルクリックでも）\n文字をクリック → 打つ → Enter · Esc で元のまま",
    ),
    (
        "DIM",
        "長さ・直径・半径・角度の寸法を付ける（何個でも続けて）\n線か円 → 位置 / 2 点 → 位置 / 線 2 本で角度 · Enter 終了",
    ),
    (
        "DIMLINEAR",
        "水平か垂直の長さだけを測る寸法を付ける\n線か 2 点 → 位置 · H 水平 / V 垂直に固定",
    ),
    (
        "DIMALIGNED",
        "斜めの線の、線に沿った長さの寸法を付ける\n線か 2 点 → 位置",
    ),
    (
        "DIMRADIUS",
        "円と円弧に半径（R）の寸法を付ける\n円か円弧をクリック → 文字の位置",
    ),
    (
        "DIMDIAMETER",
        "円と円弧に直径（φ）の寸法を付ける\n円か円弧をクリック → 文字の位置",
    ),
    (
        "DIMANGULAR",
        "2 本の線の間の角度の寸法を付ける\n1 本目の線 → 2 本目の線 → 位置",
    ),
    (
        "ERASE",
        "選んだ図形を消す（先に選んであればすぐ消える）\n図形を選ぶ → Enter · 選んで Delete でも",
    ),
    (
        "MOVE",
        "選んだ図形を移動する\n図形を選ぶ → Enter → 基点 → 目的点",
    ),
    (
        "COPY",
        "選んだ図形を複写する（何個でも続けて置ける）\n図形を選ぶ → Enter → 基点 → 目的点 → … · Enter で終了",
    ),
    (
        "STRETCH",
        "交差窓に入った点だけを動かして形を変える\n右→左ドラッグで囲む → Enter → 基点 → 目的点",
    ),
    (
        "ROTATE",
        "選んだ図形を回転する（角度は度）\n図形を選ぶ → Enter → 基点 → 角度 · C でコピー",
    ),
    (
        "SCALE",
        "選んだ図形を拡大縮小する\n図形を選ぶ → Enter → 基点 → 尺度 · C でコピー",
    ),
    (
        "MIRROR",
        "選んだ図形を対称軸で反転した複写を作る\n図形を選ぶ → Enter → 軸の 2 点 → 元を消すか Y / N",
    ),
    (
        "TRIM",
        "図形のクリックした部分を交点で切り取る（境界の指定は不要）\n切る部分をクリックかなぞる · Shift で伸ばす",
    ),
    (
        "EXTEND",
        "クリックした側の端を、次の交点まで伸ばす\n伸ばす端をクリックかなぞる · Shift で切り取る",
    ),
    (
        "FILLET",
        "角をはさむ 2 本を指して丸める（半径は次回も使われる）\nR で半径 → 1 本目 → 2 本目 → … · P で全部の角",
    ),
    (
        "CHAMFER",
        "角をはさむ 2 本を指して面取り（距離は次回も使われる）\nD で距離 2 つ → 1 本目 → 2 本目 · P で全部の角",
    ),
    (
        "OFFSET",
        "図形を平行にずらした複写を作る（距離は次回も使われる）\n図形をクリック → 置く側 · 数字で距離 / T 通過点 / M 続けて",
    ),
    (
        "GROUP",
        "選んだ図形を 1 つのグループにまとめる\n図形を選ぶ → Enter → 名前（Enter で既定名）",
    ),
    (
        "UNGROUP",
        "選んだ図形が属するグループを解く（図形は残る）\n図形を選ぶ → Enter",
    ),
    (
        "EXPLODE",
        "ポリラインを線分と円弧に、コンポーネントを中身に分解する\n図形を選ぶ → Enter",
    ),
    (
        "COMPONENT",
        "選んだ図形をコンポーネントにし、その場で配置に置き換える\n図形を選ぶ → Enter → 基点 → 名前（Enter で既定名）",
    ),
    (
        "INSERT",
        "コンポーネントを配置する\n名前 → 位置 → 回転角（Enter で 0）→ 倍率（Enter で 1）",
    ),
    (
        "REDEFINE",
        "コンポーネントの中身を差し替える（全部の配置に反映）\n図形を選ぶ → Enter → 基点 → 差し替える名前",
    ),
    (
        "EDITCOMP",
        "コンポーネントをその場で、いつものコマンドで編集する\n配置をクリック → 編集 → ENDCOMP で確定",
    ),
    (
        "ENDCOMP",
        "コンポーネントの編集を終え、定義へ書き戻す\nすぐ実行",
    ),
    (
        "COMPONENTS",
        "コンポーネントのパネルを開閉する（配置・パラメータの変更）\nすぐ実行",
    ),
    (
        "PARAM",
        "コンポーネントにパラメータを宣言する（型は既定値から決まる）\nコンポーネント名 → パラメータ名 → 既定値",
    ),
    (
        "BIND",
        "コンポーネントの座標をパラメータの式で動かす\n編集中は点をクリック → X / Y → 式（番号で選べる）",
    ),
    (
        "PSET",
        "配置のパラメータの値を変える\n配置をクリック → パラメータ名 → 値 · R でリセット",
    ),
    (
        "DIST",
        "2 点の間の長さ・横と縦の差・角度を測る（図面は変わらない）\n1 点目 → 2 点目 · 続けて指すと合計も · Enter で終了",
    ),
    (
        "ID",
        "点の座標を調べる（図面は変わらない）\n点をクリック",
    ),
    (
        "ZOOM",
        "見たい所へ寄る（全体表示・前の表示も）\n2 点で囲む · A 全体 · P 前の表示 · 2 で 2 倍",
    ),
    (
        "PAN",
        "表示を動かす（拡大の度合いは変えない）\nつかむ点 → 動かす先 · 中ボタンのドラッグでも",
    ),
    (
        "UNDO",
        "直前の操作を 1 つ取り消す（コマンドの途中では 1 手戻る）\nすぐ実行 · Ctrl+Z でも · REDO でやり直す",
    ),
    ("REDO", "UNDO で取り消した操作を 1 つやり直す\nすぐ実行 · Ctrl+Y でも"),
    ("LAYER", "レイヤパネルを開閉する（作成・表示・ロック・現在レイヤ）\nすぐ実行"),
    (
        "LAYISO",
        "選んだ図形のレイヤだけを表示する\n図形を選ぶ → Enter · もう一度打つと、元の表示に戻る",
    ),
    (
        "LAYOFF",
        "クリックした図形のレイヤを隠す\n図形をクリック → … · U で 1 枚戻す / Enter で終了",
    ),
    ("LAYON", "隠れているレイヤを全部表示する\nすぐ実行"),
    (
        "LAYMCUR",
        "クリックした図形のレイヤに、これから描けるようにする\n図形をクリック · 先に選んであればすぐ",
    ),
    (
        "LAYLCK",
        "クリックした図形のレイヤを、選べず変えられないようにする\n図形をクリック → … · U で 1 枚戻す / Enter で終了",
    ),
    (
        "LAYULK",
        "ロックしたレイヤを、また選べるようにする\nロック中の図形をクリック → … · Enter で終了",
    ),
    (
        "PROPERTIES",
        "プロパティパネルを開閉する（選んだ図形の値とレイヤ）\nすぐ実行 · Ctrl+1 でも",
    ),
    (
        "SELECTALL",
        "表示中でロックされていないレイヤの図形をすべて選ぶ\nすぐ実行 · Ctrl+A でも",
    ),
    (
        "SELECTSIMILAR",
        "種類・レイヤ・色が同じ図形をまとめて選ぶ\n見本を選ぶ → Enter · 先に選んであればすぐ",
    ),
    (
        "COPYCLIP",
        "選んだ図形をクリップボードへコピーする\nすぐ実行 · Ctrl+C でも",
    ),
    (
        "COPYBASE",
        "基点を指して、選んだ図形をコピーする\n図形を選ぶ → Enter → 基点 · Ctrl+Shift+C でも",
    ),
    (
        "CUTCLIP",
        "選んだ図形をクリップボードへ移す（図面からは消える）\nすぐ実行 · Ctrl+X でも",
    ),
    (
        "PASTECLIP",
        "コピーした図形を貼り付ける（別の図面からも）\n位置 · Ctrl+V でも",
    ),
    (
        "PASTEORIG",
        "コピーした図形を、元と同じ座標に貼り付ける\nすぐ実行",
    ),
    ("NEW", "新しい図面にする（未保存なら確かめる）\nすぐ実行 · Ctrl+N でも"),
    ("OPEN", "図面ファイル（.ymc / .dxf）を開く（未保存なら確かめる）\nすぐ実行 · Ctrl+O でも"),
    ("SAVE", "図面を上書き保存する\nすぐ実行 · Ctrl+S でも"),
    (
        "SAVEAS",
        "名前を付けて保存する（拡張子で .ymc / .dxf を選ぶ）\nすぐ実行 · Ctrl+Shift+S でも",
    ),
    (
        "PRINT",
        "紙に印刷するか、PDF に保存する（紙の見本を見ながら）\nすぐ実行 · Ctrl+P でも",
    ),
    ("QUIT", "ymcad を終了する（未保存なら確かめる）\nすぐ実行 · Ctrl+Q でも"),
];

/// コマンド名（正式名）に対応する説明。無ければ `None`。
#[must_use]
pub fn description(name: &str) -> Option<&'static str> {
    HELP.iter().find(|(n, _)| *n == name).map(|(_, d)| *d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::COMMANDS;

    /// 全コマンドに説明があること。コマンドを足して説明を書き忘れると落ちる。
    #[test]
    fn every_command_has_a_description() {
        for spec in COMMANDS {
            assert!(
                description(spec.name).is_some(),
                "{} の説明が無い（cmdline/command_help.rs の HELP に足す）",
                spec.name
            );
        }
    }

    /// 表の名前がすべて実在するコマンドで、重複が無いこと。
    /// 名前を打ち間違えると、その説明は黙って使われない。
    #[test]
    fn help_table_has_no_stray_or_duplicate_names() {
        let mut seen = std::collections::BTreeSet::new();
        for (name, _) in HELP {
            assert!(
                COMMANDS.iter().any(|c| c.name == *name),
                "{name} というコマンドは無い"
            );
            assert!(seen.insert(*name), "{name} が表で重複している");
        }
        assert_eq!(HELP.len(), COMMANDS.len());
    }

    /// 説明が空でなく、1 行目（何をするか）と 2 行目（流れ）の 2 行であること。
    /// 候補の一行説明をそのまま写しただけになっていないこと。
    #[test]
    fn descriptions_have_a_lead_and_a_flow_line() {
        for spec in COMMANDS {
            let text = description(spec.name).unwrap_or_default();
            let lines: Vec<&str> = text.lines().collect();
            assert_eq!(lines.len(), 2, "{}: 2 行で書く（{text:?}）", spec.name);
            assert!(
                lines.iter().all(|l| !l.trim().is_empty()),
                "{}: 空の行がある",
                spec.name
            );
            assert_ne!(lines[0], spec.summary, "{}: 一行説明と同じ", spec.name);
        }
    }

    /// 1 行が全角 30 文字ぶん（半角は 0.5）以内であること。ヒントの枠の最大幅で折り返さない目安。
    #[test]
    fn lines_are_short_enough_not_to_wrap() {
        const MAX_UNITS: f64 = 30.0;
        for (name, text) in HELP {
            for line in text.lines() {
                let units: f64 = line
                    .chars()
                    .map(|c| if c.is_ascii() { 0.5 } else { 1.0 })
                    .sum();
                assert!(
                    units <= MAX_UNITS,
                    "{name}: 長すぎる（{units} > {MAX_UNITS}）: {line}"
                );
            }
        }
    }

    /// 区切りに全角スペースを使っていないこと（` · ` で区切る）。
    #[test]
    fn no_ideographic_space_as_a_separator() {
        for (name, text) in HELP {
            assert!(
                !text.contains('\u{3000}'),
                "{name}: 全角スペースがある: {text}"
            );
        }
    }

    #[test]
    fn unknown_names_have_no_description() {
        assert_eq!(description("NOSUCH"), None);
        assert_eq!(
            description("L"),
            None,
            "エイリアスでは引かない（正式名だけ）"
        );
    }
}
