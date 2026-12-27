//! エラー型。

use std::fmt;
use std::io;

/// `cad-core` の共通 Result 型。
pub type Result<T, E = CadError> = std::result::Result<T, E>;

/// `cad-core` が返すエラー。
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum CadError {
    /// 指定された ID のエンティティが存在しない（削除済み、または世代違い）。
    EntityNotFound,

    /// 指定された ID のレイヤが存在しない。
    LayerNotFound,

    /// 指定された ID のグループが存在しない。
    GroupNotFound,

    /// 指定された ID のコンポーネント定義が存在しない。
    DefinitionNotFound,

    /// コンポーネントの入れ子が循環する（定義が自分自身を含む）。
    ///
    /// 循環した定義は解決を無限再帰させるので、**図面に入れる前にコマンドが弾く**。
    DefinitionCycle {
        /// 中身を入れようとした定義の名前。
        outer: String,
        /// 中に入れようとした定義の名前。`outer` 自身か、`outer` を（直接・間接に）含む定義。
        inner: String,
    },

    /// コンポーネントの中身が使っているので、レイヤを削除できない。
    LayerInUse {
        /// 削除しようとしたレイヤの名前。
        layer: String,
        /// そのレイヤを中身が使っているコンポーネントの名前。
        components: Vec<String>,
    },

    /// 書き出すと、あとで開けないファイルになる図面。中身は原因の説明。
    ///
    /// 書く前に確かめて断るので、前に保存したファイルは変わらない。
    Unsavable(String),

    /// 復元しようとしたスロットが既に埋まっている。
    ///
    /// Undo / Redo で元の ID のまま戻せなかったことを意味し、
    /// 発生した時点でアリーナのスロット割り当て方針にバグがある。
    SlotOccupied,

    /// ジオメトリとして成立しない入力（長さ 0 の線分、半径 0 の円、共線な 3 点など）。
    DegenerateGeometry(&'static str),

    /// 値が大きすぎて、できる図形の座標が f64 に収まらない。
    TooLarge,

    /// 操作が許可されていない（ロックされたレイヤ上のエンティティなど）。
    NotEditable(&'static str),

    /// DWG のファイル。ymcad では読めない。
    Dwg,

    /// ファイルの読み書きに失敗した。中身は人に見せる理由（`std::io::Error` はこの型が要求する
    /// `Eq` を実装しないので、持てない）。
    Io(String),

    /// DXF などの構文として成立しない入力。`line` は 1 始まりの行番号
    /// （厳密な対応が取れない場合はファイル末尾の行数）。
    Parse {
        /// エラー箇所の行番号（1 始まり）。
        line: usize,
        /// 人間向けの説明。
        message: String,
    },

    /// バイナリの形式（ネイティブ形式 `.ymc` と、バイナリ形式の DXF）として成立しない入力。
    ///
    /// バイナリなので行番号を持たず、代わりに先頭からのバイトオフセットを持つ。
    /// テキスト形式の [`Self::Parse`] と分けているのは、
    /// 「N 行目」という説明がバイナリでは意味を持たないため。
    Format {
        /// エラー箇所の先頭からのバイトオフセット（0 始まり）。
        offset: usize,
        /// 人間向けの説明。
        message: String,
    },
}

// OS の文（`No such file or directory (os error 2)`）では、何をすればよいか分かりにくい。よくある理由は
// 日本語にする。
impl CadError {
    /// 日本語の名前は、80 字あまりでこうなる（Linux の上限は 255 バイト）。
    const NAME_TOO_LONG: &str = "名前が長すぎます";

    /// ファイルを読めなかった。
    #[must_use]
    pub fn cannot_read(e: &io::Error) -> Self {
        use io::ErrorKind as Kind;
        let why = match e.kind() {
            Kind::NotFound | Kind::NotADirectory => "ファイルが見つかりません",
            Kind::IsADirectory => "ファイルではなく、フォルダーです",
            Kind::PermissionDenied => "読む権限がありません",
            Kind::InvalidFilename => Self::NAME_TOO_LONG,
            _ => return Self::other_io(e),
        };
        Self::Io(why.to_owned())
    }

    /// ファイルを書けなかった。
    #[must_use]
    pub fn cannot_write(e: &io::Error) -> Self {
        use io::ErrorKind as Kind;
        let why = match e.kind() {
            Kind::NotFound | Kind::NotADirectory => "保存先のフォルダーが見つかりません",
            Kind::IsADirectory => "同じ名前のフォルダーがあります",
            Kind::AlreadyExists => "フォルダーを作る所に、同じ名前のファイルがあります",
            Kind::PermissionDenied => "書く権限がありません",
            Kind::ReadOnlyFilesystem => "書き込めない場所です（読み取り専用）",
            Kind::StorageFull | Kind::QuotaExceeded => "空き容量が足りません",
            Kind::InvalidFilename => Self::NAME_TOO_LONG,
            _ => return Self::other_io(e),
        };
        Self::Io(why.to_owned())
    }

    fn other_io(e: &io::Error) -> Self {
        Self::Io(format!("入出力エラー: {e}"))
    }
}

impl fmt::Display for CadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EntityNotFound => write!(f, "エンティティが見つかりません"),
            Self::LayerNotFound => write!(f, "レイヤが見つかりません"),
            Self::GroupNotFound => write!(f, "グループが見つかりません"),
            Self::DefinitionNotFound => write!(f, "コンポーネント定義が見つかりません"),
            Self::DefinitionCycle { outer, inner } if outer == inner => {
                write!(f, "コンポーネント「{outer}」の中に「{outer}」自身は入れられません")
            }
            Self::DefinitionCycle { outer, inner } => write!(
                f,
                "コンポーネント「{outer}」の中に「{inner}」は入れられません（「{inner}」が「{outer}」を含んでいます）"
            ),
            Self::LayerInUse { layer, components } => write!(
                f,
                "レイヤ「{layer}」はコンポーネント{}の中身が使っているので削除できません",
                quoted_names(components)
            ),
            Self::Unsavable(why) => write!(
                f,
                "このまま書くと開けないファイルになるので、書き込みをやめました（書き込み先はそのままです）。原因: {why}"
            ),
            Self::SlotOccupied => write!(f, "復元先のスロットが既に使用されています"),
            Self::DegenerateGeometry(what) => {
                write!(f, "ジオメトリとして成立しません: {what}")
            }
            Self::TooLarge => write!(
                f,
                "大きすぎて図形にできません。小さい値か、近い点を指定してください"
            ),
            Self::NotEditable(why) => write!(f, "編集できません: {why}"),
            Self::Dwg => write!(
                f,
                "DWG は読めません。元の CAD で DXF に書き出してから開いてください"
            ),
            Self::Io(why) => write!(f, "{why}"),
            Self::Parse { line, message } => write!(f, "{line} 行目: {message}"),
            Self::Format { offset, message } => {
                write!(f, "{offset} バイト目: {message}")
            }
        }
    }
}

impl std::error::Error for CadError {}

/// 文に並べる名前の最大数。
const MAX_LISTED_NAMES: usize = 5;

/// 名前を「A」「B」の形で並べる。多ければ [`MAX_LISTED_NAMES`] 個で打ち切り、残りの数を添える。
pub(crate) fn quoted_names<S: AsRef<str>>(names: &[S]) -> String {
    let shown = names.iter().take(MAX_LISTED_NAMES);
    let mut list: String = shown.map(|n| format!("「{}」", n.as_ref())).collect();
    if let Some(rest @ 1..) = names.len().checked_sub(MAX_LISTED_NAMES) {
        list += &format!("ほか {rest} 個");
    }
    list
}
