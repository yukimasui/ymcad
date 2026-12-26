//! 一覧で探すときの言い換え。名前にも説明にも無い、使う人が思いつく言葉を書く。
//!
//! コマンドを足したら、ここにも足す（テストが、無いものを知らせる）。読みは、変換しなくても探せるように書く。
//! カタカナとひらがなは区別しないので、どちらかだけでよい。2 文字以上の言葉は、打った言葉の中にあっても合う
//! （「四角」は「四角形」でも出る）。

/// （`tools::COMMANDS` の正式名、空白で区切った言い換え）。
const WORDS: &[(&str, &str)] = &[
    ("LINE", "線 直線 せん ちょくせん 線を引く せんをひく"),
    ("CIRCLE", "丸 円 まる えん サークル"),
    ("ARC", "弧 円弧 アーク えんこ カーブ 曲線"),
    (
        "RECTANGLE",
        "四角 長方形 矩形 しかく くけい ちょうほうけい 正方形",
    ),
    ("POLYLINE", "折れ線 連続線 おれせん ポリライン つながった線"),
    (
        "POLYGON",
        "多角形 たかくけい 正多角形 三角形 五角形 六角形 八角形",
    ),
    ("XLINE", "補助線 作図線 構築線 ほじょせん 無限"),
    ("TEXT", "文字 注記 もじ テキスト 文章"),
    ("TEXTEDIT", "文字 直す 編集 もじ 書き換え"),
    ("DIM", "寸法 すんぽう 長さ"),
    ("DIMLINEAR", "寸法 すんぽう 長さ"),
    ("DIMALIGNED", "寸法 すんぽう 平行 斜め"),
    ("DIMRADIUS", "寸法 すんぽう 半径 はんけい"),
    ("DIMDIAMETER", "寸法 すんぽう 直径 ちょっけい"),
    ("DIMANGULAR", "寸法 すんぽう 角度 かくど"),
    ("ERASE", "消す 削除 けす さくじょ 消しゴム"),
    ("MOVE", "移動 動かす いどう うごかす"),
    ("COPY", "複写 コピー ふくしゃ 複製"),
    ("STRETCH", "伸縮 伸ばす 縮める ストレッチ 引き伸ばし"),
    ("ROTATE", "回転 回す かいてん まわす"),
    ("SCALE", "拡大 縮小 尺度 倍率 大きさ かくだい しゅくしょう"),
    ("MIRROR", "鏡像 反転 対称 ミラー きょうぞう はんてん"),
    ("TRIM", "切る 切り取り トリム きる はみ出し"),
    ("EXTEND", "伸ばす 延長 のばす えんちょう"),
    ("FILLET", "角丸 丸める フィレット かどまる まるめる アール"),
    ("CHAMFER", "面取り 角 めんとり 斜め"),
    ("OFFSET", "平行 平行線 二重線 オフセット へいこう 等間隔"),
    ("JOIN", "つなぐ 結合 まとめる 連結 つなげる けつごう 一本"),
    ("BREAK", "分ける 分割 切断 部分削除 ぶんかつ 開口 わける"),
    (
        "LENGTHEN",
        "長さ 伸ばす 縮める 短く 長く ながさ ちぢめる のばす",
    ),
    ("GROUP", "まとめる グループ 結合 けつごう"),
    ("UNGROUP", "グループ解除 ばらす 解く"),
    ("EXPLODE", "分解 ばらす ぶんかい"),
    ("COMPONENT", "部品 ブロック ぶひん 登録"),
    ("INSERT", "部品 ブロック 配置 挿入 そうにゅう"),
    ("REDEFINE", "部品 ブロック 差し替え"),
    ("EDITCOMP", "部品 ブロック 編集"),
    ("ENDCOMP", "部品 ブロック 終わる"),
    ("COMPONENTS", "部品 ブロック 一覧"),
    ("PARAM", "部品 変数 パラメータ"),
    ("BIND", "部品 式 変数"),
    ("PSET", "部品 変数 値"),
    ("DIST", "測る 距離 長さ 計測 はかる きょり"),
    ("ID", "座標 位置 ざひょう"),
    ("LIST", "一覧 情報 調べる 長さ 面積 リスト しらべる"),
    ("ZOOM", "拡大 縮小 全体 ズーム 虫めがね"),
    ("PAN", "画面 スクロール ずらす 手のひら"),
    ("UNDO", "元に戻す 取り消し もどす もどる 戻る 戻す"),
    ("REDO", "やり直し やり直す やりなおす やりなおし"),
    ("LAYER", "レイヤー 画層 がそう 層"),
    ("LAYISO", "レイヤー 画層 だけ 単独 分離"),
    ("LAYOFF", "レイヤー 画層 隠す 非表示 かくす 消す"),
    ("LAYON", "レイヤー 画層 全部 表示 ぜんぶ"),
    ("LAYMCUR", "レイヤー 画層 現在 切り替え"),
    ("LAYLCK", "レイヤー 画層 ロック 固定 鍵"),
    ("LAYULK", "レイヤー 画層 ロック 解除 鍵"),
    ("HATCH", "塗り ハッチ 斜線 塗りつぶし 模様 ぬりつぶし"),
    ("AREA", "面積 広さ はかる 測る めんせき ひろさ"),
    ("PROPERTIES", "性質 属性 色 変更 ぞくせい"),
    ("SELECTALL", "全選択 全部 ぜんぶ 全部選ぶ"),
    ("SELECTSIMILAR", "類似 似た 同じ"),
    ("COPYCLIP", "コピー 写す"),
    ("COPYBASE", "コピー 写す 基準点"),
    ("CUTCLIP", "カット 切り取り"),
    ("PASTECLIP", "ペースト 貼る はりつけ"),
    ("PASTEORIG", "ペースト 貼る はりつけ 同じ位置"),
    ("NEW", "新しい 新規作成 しんき"),
    ("OPEN", "ファイル 読み込み ひらく"),
    ("SAVE", "ファイル セーブ ほぞん"),
    ("SAVEAS", "ファイル 別名 書き出し DXF ほぞん"),
    ("PRINT", "印刷 プリンタ いんさつ 紙 PDF 刷る"),
    (
        "EXPORT",
        "書き出し SVG PNG PDF 画像 エクスポート 出力 かきだし がぞう",
    ),
    ("QUIT", "閉じる 終わる おわる しゅうりょう"),
    ("HELP", "ヘルプ 使い方 助け 説明 へるぷ"),
];

/// コマンドの言い換え。無ければ空。
pub fn of(command: &str) -> &'static str {
    WORDS
        .iter()
        .find(|(name, _)| *name == command)
        .map_or("", |(_, words)| words)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools;

    /// どのコマンドにも言い換えがあること。落ちたら、使う人が思いつく言葉を [`WORDS`] に足す。
    #[test]
    fn every_command_has_other_words() {
        let missing: Vec<&str> = tools::COMMANDS
            .iter()
            .map(|c| c.name)
            .filter(|name| of(name).is_empty())
            .collect();
        assert!(missing.is_empty(), "言い換えが無い: {missing:?}");
    }

    /// 名前が実在し、重なっていないこと（打ち間違えると黙って使われない）。
    #[test]
    fn the_names_exist_and_are_unique() {
        let mut seen = std::collections::BTreeSet::new();
        for (name, words) in WORDS {
            assert!(
                tools::lookup(name).is_some_and(|c| c.name == *name),
                "{name} というコマンドは無い"
            );
            assert!(seen.insert(name), "{name} が 2 回ある");
            assert!(!words.trim().is_empty(), "{name}");
        }
    }
}
