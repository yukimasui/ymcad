//! 読んだ中間表現から [`Document`] を組み立てる。
//!
//! # ブロック → コンポーネント（Issue #109、ADR-0050）
//!
//! - `BLOCK` はコンポーネント定義、`INSERT` はインスタンスにする。
//!   ただしモデル空間・ペーパー空間（`*Model_Space` / `*Paper_Space…`、R12 では
//!   `$MODEL_SPACE` / `$PAPER_SPACE`）と外部参照（70 のフラグ 4 / 8）は定義にしない。
//! - 名前の付いたブロックは参照されていなくても定義にする（図面の部品の一覧として残す）。
//!   匿名ブロック（`*U…` `*D…` など）は `INSERT` から参照されているときだけ定義にする。
//! - DXF のブロック名は大文字・小文字を区別しない。名前は**最初に出てきた綴りのまま**
//!   定義名にし、参照は大文字にそろえて引く。同じ名前（大文字・小文字違いを含む）の
//!   2 つ目以降のブロックと、名前の無いブロックは使わずに警告する。
//! - 前方参照・入れ子があるので、先に全部の定義の器（中身が空）を作って ID を決め、
//!   次に**内側が先になる順**で中身を入れる。循環する参照は、その順を決める深さ優先探索で
//!   見つけた後退辺の `INSERT` だけ飛ばして警告する（[`dependency_order`]）。
//!   見落としても、中身を入れるコマンドが断る（`integrity::check_contents`）。
//! - `INSERT` の変換が相似（反転を含む）ならインスタンス、縦横の倍率が違えば
//!   その `INSERT` だけ中身を行列で写した通常の図形へ展開する（[`super::xform`]）。
//! - 属性のあるブロック参照は、参照と属性の文字を 1 つのグループにする（ADR-0080）。
//! - 寸法（`*D…`）と表（`*T…`）の絵のブロックは、定義にしない。寸法は、作った寸法が絵と同じに見えれば
//!   寸法の図形にする（ADR-0085）。ほかの寸法と表は、展開して 1 つのグループにする（ADR-0078）。定義の中に
//!   グループは無いので、ブロックの中では、ばらの線と文字になる。
//! - 展開すると、置いた側に従っていた中身（レイヤ 0・BYBLOCK）には、従う相手が無くなる。置いた側の
//!   レイヤと色を持たせる（[`Owner`]。見た目が変わらないように。ADR-0077・0078）。
//!
//! 組み立ては**コマンド経由だけ**で行い、最後に Undo 履歴を消して未保存の印も外す
//! （`Document` の変更経路は `Command` しかない。`cad-core` 全体の不変条件）。

mod dimension;

use std::collections::{BTreeSet, HashMap, HashSet};

use self::dimension::Placements;
use super::looks::Looks;
use super::lost::{listed, Kinds, Lost, SHAPE};
use super::objects::Handle;
use super::range::{is_insert_sound, is_point_sound, Reaches};
use super::xform::{transform_geometry, Affine, InsertXform, Shape};
use super::{
    shapes, BlockRecord, InsertRecord, LayerRecord, Parsed, RawEntity, RawShape, ReadReport, Tally,
};
use crate::command::{
    AddEntities, AddLayer, CreateGroup, DefineComponent, SetDefinitionContents, SetDrawingSettings,
    SetLayerProperties,
};
use crate::component::{DefinitionId, DefinitionTable, Instance, MAX_NESTING_DEPTH};
use crate::document::Document;
use crate::entity::{Entity, EntityId, Geometry};
use crate::error::{CadError, Result};
use crate::geom::tolerance::is_zero_len;
use crate::geom::{HatchFill, Point2, Vec2};
use crate::layer::{AciColor, ColorSpec, LayerId};
use crate::settings::DrawingSettings;

/// 読み込みで適用するコマンドの名前（履歴は最後に消すので画面には出ない）。
const COMMAND_NAME: &str = "DXF_IMPORT";

/// ブロックのフラグ（70）のうち外部参照を表すもの（4 = 外部参照、8 = オーバーレイ）。
/// 外部参照は非スコープなので定義にしない。
const XREF_FLAGS: i32 = 4 | 8;

/// ブロックのフラグ（70）の「匿名ブロック」。
const ANONYMOUS_FLAG: i32 = 1;

/// MINSERT 1 個で並べる数の上限。
///
/// 壊れたファイルの 70 / 71 が 32767 × 32767（約 10 億個）のような値でも、
/// メモリを使い果たさないための歯止め。天井の格子のような実用の配列（数百 × 数百）は収まる。
const MAX_MINSERT_ITEMS: usize = 100_000;

/// `INSERT` から増やす図形の数の上限（図面全体で）。縦横別倍率の展開と、MINSERT で並べる数を合わせて数える。
///
/// - 展開は入れ子の段ごとに掛け算で増える。縦横別倍率の INSERT が 1 段に 10 個 × 8 段入れ子になった
///   24 KB ほどの DXF から 1,100 万図形・4.2 GB・8.6 秒（9 段ならメモリが尽きる）になった（PR #111 の
///   レビューで実測）
/// - MINSERT は、1 件ずつなら [`MAX_MINSERT_ITEMS`] に収まっていても、20 件あれば 200 万図形・370 MB になる
///   （1 KB の DXF。Issue #137）
///
/// 線分なら 190 MB、頂点の多い折れ線（[`VERTICES_PER_ENTITY`]）でも 900 MB・1 秒ほどで止まる。
/// 実務の図面は大きくても数十万図形で、増やすのはその一部なので、まともなファイルがこの上限に当たる
/// ことはまず無い。超えたぶんは読まずに警告する。
const MAX_EXPANDED_ENTITIES: usize = 1_000_000;

/// 折れ線は、この数の頂点ごとに、図形 1 つぶん多く数える（[`MAX_EXPANDED_ENTITIES`] と比べるとき）。
///
/// 図形の数だけでは、頂点の多い折れ線を並べた 700 バイトの DXF で、上限に届く前にメモリが尽きる。
/// 円も、縦横の倍率が違うと 70 頂点ほどの折れ線になる。
const VERTICES_PER_ENTITY: usize = 16;

/// 文字は、中身のこの数のバイトごとに、図形 1 つぶん多く数える（[`MAX_EXPANDED_ENTITIES`] と比べるとき）。
///
/// 1 字ごとに字の線を全部たどって範囲を求めるので、頂点より時間がかかる。10 万字の文字を並べた 300 KB の
/// DXF で、1 秒ほど。
const BYTES_PER_ENTITY: usize = 4;

/// 図面全体で、曲線の近似に使った頂点がこの数を超えたら、残りの曲線は粗くする（[`super::curve::Budget`]）。
///
/// 楕円なら 2 万個ほど。実務の図面の曲線は、多くても数千本で、ここには届かない。
const FINE_CURVE_VERTICES: usize = 2_000_000;

/// 曲線の近似に使う頂点の数の上限（図面全体で）。これを超える曲線は読まない。
///
/// 粗くした楕円は 1 つ 30 頂点ほどなので、合わせて 27 万個ほどまで。楕円だけの 19 MB の DXF で、
/// 860 MB・3.5 秒になる（上限が無いと、1.5 GB・9 秒）。
const MAX_CURVE_VERTICES: usize = 10_000_000;

/// 読み込みの上限。テストで小さな値を差し込めるように引数で渡す。
#[derive(Clone, Copy, Debug)]
pub(super) struct Limits {
    /// 縦横別倍率の展開と MINSERT で増やす図形の数の上限（図面全体で）。
    pub max_expanded: usize,
    /// 曲線の近似に使う頂点がこの数を超えたら、残りの曲線は粗くする。
    pub fine_vertices: usize,
    /// 曲線の近似に使う頂点の数の上限。超える曲線は読まない。
    pub max_vertices: usize,
}

impl Limits {
    /// 実際の読み込みで使う上限。
    pub(super) const DEFAULT: Self = Self {
        max_expanded: MAX_EXPANDED_ENTITIES,
        fine_vertices: FINE_CURVE_VERTICES,
        max_vertices: MAX_CURVE_VERTICES,
    };
}

/// 警告に並べるブロック名の最大数。残りは「ほか N 件」にまとめる。
const MAX_LISTED_NAMES: usize = 5;

/// モデル空間・ペーパー空間を表すブロック名か。
pub(super) fn is_layout_block(name: &str) -> bool {
    let upper = name.to_uppercase();
    [
        "*MODEL_SPACE",
        "*PAPER_SPACE",
        "$MODEL_SPACE",
        "$PAPER_SPACE",
    ]
    .iter()
    .any(|prefix| upper.starts_with(prefix))
}

fn is_anonymous(block: &BlockRecord) -> bool {
    block.name.starts_with('*') || block.flags & ANONYMOUS_FLAG != 0
}

fn is_xref(block: &BlockRecord) -> bool {
    block.flags & XREF_FLAGS != 0
}

/// 件数と、その対象の名前（重複なし）。
#[derive(Default)]
struct Names {
    count: usize,
    names: BTreeSet<String>,
}

impl Names {
    fn add(&mut self, name: &str) {
        self.count += 1;
        let shown = if name.trim().is_empty() {
            "（名前なし）"
        } else {
            name
        };
        self.names.insert(shown.to_owned());
    }

    fn list(&self) -> String {
        let mut shown: Vec<&str> = self
            .names
            .iter()
            .take(MAX_LISTED_NAMES)
            .map(String::as_str)
            .collect();
        let rest = self.names.len().saturating_sub(MAX_LISTED_NAMES);
        let tail = format!("ほか {rest} 件");
        if rest > 0 {
            shown.push(&tail);
        }
        shown.join("、")
    }
}

/// 展開の中で起きたことの通し番号。
///
/// 展開の中の出来事は、外側の `INSERT`（ファイル上の 1 件）ごとに 1 回だけ警告に数える。
/// 外側の `INSERT` を変換する前後で比べ、増えていればその `INSERT` で起きたとみなす。
#[derive(Clone, Copy, Default, PartialEq)]
struct ExpansionHits {
    /// 形が潰れた（行列が退化した、近似できない図形があった）。
    degenerate: usize,
    /// 入れ子が深すぎた。
    too_deep: usize,
    /// 展開で作る図形の上限に達した。
    budget: usize,
    /// 寸法や表の絵の中に、読めない線があった。絵のブロックは定義にならないので、ほかでは数えない。
    missing: usize,
}

/// 組み立て中に数える、警告のもと。
///
/// **件数はファイル上の件数**（`Tally` と同じ意味）。縦横別倍率で展開されるブロックは必ず定義にも
/// なり、その中身の問題（循環・未定義の参照など）は定義の中身を入れるときに 1 回数えているので、
/// 展開の中では数えない。展開でしか起きないこと（[`ExpansionHits`]）は外側の `INSERT` ごとに 1 回。
#[derive(Default)]
struct Log {
    /// 読むときに数えたもの（図面の図形と、定義にしたブロックのぶん）。
    tally: Tally,
    /// 図面に入れなかった用紙（レイアウト）の図形。
    layouts: Kinds,
    /// 表せなかった見た目。
    looks: Looks,
    /// モデル空間に見える形が無いので、用紙の図形を図面に入れた。
    shows_paper: bool,
    /// 縦横の倍率が違うので展開した `INSERT` の数。
    expanded: usize,
    /// 倍率 0 などで潰れるので読まなかった `INSERT` の数。
    degenerate_inserts: usize,
    /// 展開の中で形が潰れて表せない図形があった `INSERT` の数。
    expansion_degenerate: usize,
    /// 展開で作る図形が上限に達して、展開を途中で打ち切った `INSERT` の数。
    expansion_truncated: usize,
    /// 展開と MINSERT で増やした図形の数（図面全体。[`Limits::max_expanded`] と比べる）。頂点の多い
    /// 折れ線は、多めに数える（[`VERTICES_PER_ENTITY`]）。
    expanded_entities: usize,
    /// 展開の中で起きたこと。外側の `INSERT` 1 件ごとに 1 回だけ数えるための通し番号。
    hits: ExpansionHits,
    /// 寸法の図形として読めた寸法。
    dimensions: HashSet<*const RawEntity>,
    /// 縦横の倍率が違うブロック参照の中にあって、寸法の図形にしなかった寸法と、線か文字が出たか。
    stretched: HashMap<*const RawEntity, bool>,
    /// 絵の中の線の一部が読めなかった、寸法と表。
    incomplete: Kinds,
    /// 循環する参照になるので読まなかった `INSERT`。
    cycles: Names,
    /// 定義の無いブロックへの参照。
    undefined: Names,
    /// 外部参照への参照。
    xrefs: Names,
    /// モデル空間・ペーパー空間を指す参照。
    layout_refs: usize,
    /// MINSERT の個数が多すぎて読まなかった数。
    too_many_items: usize,
    /// 図面全体で増やす図形の上限に収まらないので読まなかった MINSERT の数。
    over_limit: usize,
    /// 展開の入れ子が深すぎて打ち切った `INSERT` の数。
    too_deep_expansion: usize,
    /// 名前の無いブロックの数。
    nameless_blocks: usize,
    /// 同じ名前の 2 つ目以降のブロック。
    duplicate_blocks: Names,
    /// 入れ子が [`MAX_NESTING_DEPTH`] 段を超える定義の数。
    deep_definitions: usize,
    /// 読んだ図形が 2 つ以上あるグループの数。
    groups: usize,
    /// 切り抜いて表示するブロック参照の数。
    clipped: usize,
}

impl Log {
    /// 縦横の倍率が違うブロック参照の中で、寸法の図形にしなかった寸法を、ファイル上の 1 件として数える。
    ///
    /// 定義の中でも寸法にならなかったものは、そこで数えてある。
    fn count_stretched(&mut self) {
        for (raw, is_drawn) in std::mem::take(&mut self.stretched) {
            if self.dimensions.remove(&raw) {
                let kinds = if is_drawn {
                    &mut self.tally.simplified
                } else {
                    &mut self.tally.unread
                };
                kinds.add("DIMENSION");
            }
        }
    }

    /// `before` より後に展開の中で起きたことを、ファイル上の `INSERT` 1 件として数える。
    fn count_expansion(&mut self, before: ExpansionHits) {
        let hits = self.hits;
        self.expansion_degenerate += usize::from(hits.degenerate > before.degenerate);
        self.too_deep_expansion += usize::from(hits.too_deep > before.too_deep);
        self.expansion_truncated += usize::from(hits.budget > before.budget);
    }

    /// 元のファイルにあって、図面に無いもの。多い順で、見た目だけのものは後ろ（多くなりやすいので、
    /// 混ぜると、図形が無いことが埋もれる）。
    ///
    /// 何が無いかを言えるものだけにする。近いものにした色と線種、壊れていたふくらみは入れない（警告だけ）。
    fn lost(&self) -> Vec<Lost> {
        // 理由の違いは警告に書いてある。
        let references = self.cycles.count
            + self.undefined.count
            + self.layout_refs
            + self.degenerate_inserts
            + self.expansion_degenerate
            + self.expansion_truncated
            + self.too_many_items
            + self.over_limit
            + self.too_deep_expansion;
        let others = [
            ("非表示の図形", self.tally.hidden.count()),
            ("傾いた図形", self.tally.oblique.count()),
            ("ブロック参照", references),
            ("外部参照", self.xrefs.count),
            (
                "ブロックの定義",
                self.nameless_blocks + self.duplicate_blocks.count,
            ),
            // 形は残るが、ばらの図形になる。
            ("ブロックのまとまり", self.expanded),
            ("グループ", self.groups),
            ("ブロック参照の切り抜き", self.clipped),
            ("用紙（レイアウト）の図形", self.layouts.count()),
            ("属性のひな形", self.tally.templates),
        ];
        // 線や文字にして読んだものも、上書きすると、元の種類（寸法・属性・滑らかな曲線）ではなくなる。
        let drawn = self.tally.simplified.by_name().into_iter();
        let mut drawn: Vec<Lost> = drawn.map(|l| Lost::drawn(l.name, l.count)).collect();
        if self.tally.meshes > 0 {
            drawn.push(Lost::drawn("メッシュ", self.tally.meshes));
        }
        // 開いた時点では何も変わっていないので、警告には出さない。
        if self.tally.multiline > 0 {
            drawn.push(Lost::drawn("何行もある文字", self.tally.multiline));
        }
        let mut gone = Kinds::default();
        gone.absorb(&self.tally.unread);
        gone.absorb(&self.tally.too_many);
        let mut lost = gone.by_name();
        // 絵のある寸法と無い寸法が混ざっていれば、同じ名前が 2 つ並ぶ。
        lost.extend(drawn);
        let broken = self.tally.broken.by_common_name().into_iter();
        lost.extend(broken.map(|l| Lost::new(format!("値の壊れた{}", l.name), l.count)));
        lost.extend(
            others
                .into_iter()
                .filter(|(_, count)| *count > 0)
                .map(|(name, count)| Lost::new(name, count)),
        );
        lost.sort_by_key(|l| std::cmp::Reverse(l.count));
        lost.extend(self.looks.lost());
        lost
    }

    fn warnings(&self) -> Vec<String> {
        let mut w = Vec::new();
        if self.shows_paper {
            w.push(
                "モデル空間に表示できる図形が無いので、用紙（レイアウト）の図形を表示しています\
                 （保存すると、モデル空間の図形になります）"
                    .to_owned(),
            );
        }
        if self.tally.unread.count() > 0 {
            w.push(format!(
                "読み込めない種類の図形は飛ばしました: {}",
                self.tally.unread.list()
            ));
        }
        w.extend(self.tally.simplified.simplified(self.dimensions.len()));
        if self.tally.outlined_hatches > 0 {
            w.push(format!(
                "輪が閉じていないなどで塗れないハッチング {} 件は、輪郭だけを読み込みました",
                self.tally.outlined_hatches
            ));
        }
        if self.tally.gradients > 0 {
            w.push(format!(
                "グラデーション {} 件は、1 色の塗りにしました",
                self.tally.gradients
            ));
        }
        if self.tally.coarse > 0 {
            w.push(format!(
                "曲線が多いため、{} 件は粗く近似しました（ずれは、曲線の大きさの 1000 分の 1 まで）",
                self.tally.coarse
            ));
        }
        if self.tally.too_many.count() > 0 {
            w.push(format!(
                "曲線が多すぎるため、{}は読み込みませんでした",
                self.tally.too_many.list()
            ));
        }
        if self.incomplete.count() > 0 {
            w.push(format!(
                "{}は、中の線や文字の一部を読み込めませんでした（外部参照・壊れた値など）",
                self.incomplete.list()
            ));
        }
        if self.layouts.count() > 0 {
            w.push(format!(
                "{}用紙（レイアウト）の図形 {} 件は読み込みませんでした",
                if self.shows_paper { "ほかの" } else { "" },
                self.layouts.count()
            ));
        }
        if self.tally.hidden.count() > 0 {
            w.push(format!(
                "非表示の図形 {} 件は読み込みませんでした",
                self.tally.hidden.count()
            ));
        }
        if self.tally.broken.count() > 0 {
            let kinds = self.tally.broken.by_common_name();
            // 「図形」だけなら、言い足すことは無い。
            let is_plain = kinds.iter().all(|l| l.name == SHAPE);
            let kinds = if is_plain {
                String::new()
            } else {
                format!("（{}）", listed(&kinds))
            };
            w.push(format!(
                "座標や大きさの値が壊れている図形 {} 件は読み込みませんでした{kinds}",
                self.tally.broken.count()
            ));
        }
        if self.expanded > 0 {
            w.push(format!(
                "縦横の倍率が違うブロック参照 {} 件は、コンポーネントでは表せないため普通の図形に展開しました\
                 （円・円弧と、ポリラインの円弧の区間は、楕円になるので折れ線で近似しています）",
                self.expanded
            ));
        }
        if self.tally.meshes > 0 {
            w.push(format!(
                "立体や曲面のメッシュ {} 件は、上から見た辺の線にしました",
                self.tally.meshes
            ));
        }
        if self.tally.oblique.count() > 0 {
            w.push(format!(
                "押し出し方向が Z 軸から傾いた図形 {} 件は、2D に落とせないため読み込みませんでした",
                self.tally.oblique.count()
            ));
        }
        if self.tally.broken_bulges > 0 {
            w.push(format!(
                "ふくらみの値が壊れている頂点 {} 個は、直線でつなぎました",
                self.tally.broken_bulges
            ));
        }
        if self.cycles.count > 0 {
            w.push(format!(
                "循環参照になるブロック参照 {} 件を読み込みませんでした（{}）",
                self.cycles.count,
                self.cycles.list()
            ));
        }
        if self.undefined.count > 0 {
            w.push(format!(
                "定義の無いブロックへの参照 {} 件を読み込みませんでした（{}）",
                self.undefined.count,
                self.undefined.list()
            ));
        }
        if self.xrefs.count > 0 {
            w.push(format!(
                "外部参照 {} 件は読み込みませんでした（{}）",
                self.xrefs.count,
                self.xrefs.list()
            ));
        }
        if self.layout_refs > 0 {
            w.push(format!(
                "モデル空間・ペーパー空間を指すブロック参照 {} 件を読み込みませんでした",
                self.layout_refs
            ));
        }
        if self.degenerate_inserts > 0 {
            w.push(format!(
                "倍率が 0 などで形が潰れるブロック参照 {} 件を読み込みませんでした",
                self.degenerate_inserts
            ));
        }
        if self.expansion_degenerate > 0 {
            w.push(format!(
                "縦横の倍率が違うものを含むブロック参照や寸法 {} 件は、展開すると形が潰れる図形があるため、その図形を読み込みませんでした",
                self.expansion_degenerate
            ));
        }
        if self.expansion_truncated > 0 {
            w.push(format!(
                "展開で作る図形が多すぎるため、縦横の倍率が違うブロック参照や寸法など {} 件の展開を途中で打ち切りました（その先の図形は読み込んでいません）",
                self.expansion_truncated
            ));
        }
        if self.too_many_items > 0 {
            w.push(format!(
                "並べる数が {MAX_MINSERT_ITEMS} 個を超える MINSERT {} 件を読み込みませんでした",
                self.too_many_items
            ));
        }
        if self.over_limit > 0 {
            w.push(format!(
                "図面全体で並べる図形が多すぎるため、MINSERT {} 件を読み込みませんでした",
                self.over_limit
            ));
        }
        if self.too_deep_expansion > 0 {
            w.push(format!(
                "入れ子が {MAX_NESTING_DEPTH} 段を超えるため、展開を打ち切ったブロック参照が {} 件あります",
                self.too_deep_expansion
            ));
        }
        if self.deep_definitions > 0 {
            w.push(format!(
                "入れ子が {MAX_NESTING_DEPTH} 段を超えるコンポーネントが {} 件あり、深い部分は表示されません",
                self.deep_definitions
            ));
        }
        if self.clipped > 0 {
            w.push(format!(
                "切り抜いて表示するブロック参照 {} 件は、切り抜かずに全部を表示しています",
                self.clipped
            ));
        }
        if self.groups > 0 {
            w.push(format!(
                "グループ {} 件は、まとまりを読み込みませんでした（中の図形は、1 つずつ選べます）",
                self.groups
            ));
        }
        if self.nameless_blocks > 0 {
            w.push(format!(
                "名前の無いブロック {} 件は読み込みませんでした",
                self.nameless_blocks
            ));
        }
        if self.duplicate_blocks.count > 0 {
            w.push(format!(
                "同じ名前のブロックが複数あるため、最初のものだけを使いました（{}）",
                self.duplicate_blocks.list()
            ));
        }
        w.extend(self.looks.warning());
        w
    }
}

/// ブロック（の名前の番号）→ ブロック。
struct BlockTable<'a> {
    blocks: HashMap<usize, &'a BlockRecord>,
    /// モデル空間・ペーパー空間のブロック名（参照されたときの警告の出し分けに使う）。
    layouts: HashSet<usize>,
}

impl<'a> BlockTable<'a> {
    fn new(records: &'a [BlockRecord], log: &mut Log) -> Self {
        let mut blocks = HashMap::new();
        let mut layouts = HashSet::new();
        for b in records {
            if b.name.trim().is_empty() {
                log.nameless_blocks += 1;
                continue;
            }
            let key = b.key;
            if is_layout_block(&b.name) {
                log.layouts.absorb(&b.contents.kinds());
                layouts.insert(key);
                continue;
            }
            if blocks.contains_key(&key) {
                log.duplicate_blocks.add(&b.name);
                continue;
            }
            blocks.insert(key, b);
        }
        Self { blocks, layouts }
    }

    /// 図面に入れると、目に見える形があるか。
    ///
    /// 空のブロックの参照は、図形として数えても、画面には何も出ない。
    fn has_shape(&self, entities: &[RawEntity]) -> bool {
        let is_visible = |e: &RawEntity| match &e.shape {
            RawShape::Geom(_) | RawShape::Lines(_) => true,
            RawShape::Insert(_) | RawShape::Picture(_, None) => false,
            // 絵が無くても、寸法として読める。
            RawShape::Picture(rec, Some(proposal)) => {
                let picture = self.blocks.get(&rec.key);
                picture.is_none_or(|b| b.contents.entities.is_empty()) && proposal.is_plain()
            }
        };
        let mut seen: HashSet<usize> = HashSet::new();
        let mut work = vec![entities];
        while let Some(entities) = work.pop() {
            if entities.iter().any(is_visible) {
                return true;
            }
            for key in reference_keys(entities) {
                if let Some(block) = self.blocks.get(&key).filter(|b| !is_xref(b)) {
                    if seen.insert(key) {
                        work.push(&block.contents.entities);
                    }
                }
            }
        }
        false
    }

    /// 図面に使うブロックを、ファイルに出てきた順で返す。
    ///
    /// 1 つ目は定義にするもの。2 つ目は、それに、展開するだけの絵（寸法・表のブロック）を加えたもの。
    /// 絵の中の `INSERT` が指すブロックも、定義にする（展開した所に、インスタンスとして置く）。
    fn to_use(&self, records: &'a [BlockRecord], entities: &[RawEntity]) -> [Blocks<'a>; 2] {
        let mut defined: HashSet<usize> = HashSet::new();
        let mut used: HashSet<usize> = HashSet::new();
        for (key, b) in &self.blocks {
            if !is_anonymous(b) && !is_xref(b) {
                defined.insert(*key);
            }
        }
        used.extend(&defined);
        let mut work: Vec<&[RawEntity]> = vec![entities];
        work.extend(
            used.iter()
                .map(|key| &self.blocks[key].contents.entities[..]),
        );
        while let Some(entities) = work.pop() {
            for raw in entities {
                let Some(rec) = raw.shape.reference() else {
                    continue;
                };
                let Some(b) = self.blocks.get(&rec.key).filter(|b| !is_xref(b)) else {
                    continue;
                };
                if matches!(raw.shape, RawShape::Insert(_)) {
                    defined.insert(rec.key);
                }
                if used.insert(rec.key) {
                    work.push(&b.contents.entities);
                }
            }
        }

        [defined, used].map(|keys| {
            let is_kept = |b: &&BlockRecord| {
                let kept = self.blocks.get(&b.key);
                keys.contains(&b.key) && kept.is_some_and(|&kept| std::ptr::eq(kept, *b))
            };
            records.iter().filter(is_kept).collect()
        })
    }
}

/// ブロックの並び。
type Blocks<'a> = Vec<&'a BlockRecord>;

/// 図形の並びの中の参照が指す、ブロックの番号。
fn reference_keys(raws: &[RawEntity]) -> impl Iterator<Item = usize> + '_ {
    let references = raws.iter().filter_map(|raw| raw.shape.reference());
    references.map(|rec| rec.key)
}

/// 循環を断つために落とす参照（親のブロックの番号, 参照先の番号）。
type BackEdges = HashSet<(usize, usize)>;

/// ブロックを「内側が先」の順に並べ（深さ優先の帰りがけ順）、循環を作る参照を見つける。
///
/// 辿り中のブロックへ戻る参照（後退辺）が循環を作る。それを落とせば参照は DAG になる。
/// **図面（`ENTITIES`）から参照されるブロックを根として先に辿る**ので、落ちるのは
/// 「図面から辿って最後に輪を閉じる参照」になる（A → B → A なら B の中の A）。
/// 図面で A を見れば A の中に B が見え、B の中から A へ戻る参照だけが消える。
///
/// 再帰ではなく明示的なスタックで辿る（入れ子の深いファイルでスタックを溢れさせない）。
fn dependency_order<'a>(
    used: &[&'a BlockRecord],
    entities: &[RawEntity],
) -> (Vec<&'a BlockRecord>, BackEdges) {
    /// 辿りの状態。
    #[derive(Clone, Copy, PartialEq)]
    enum Mark {
        /// 辿り中（スタックに載っている）。
        Open,
        /// 辿り終わった。
        Done,
    }

    let by_key: HashMap<usize, &'a BlockRecord> = used.iter().map(|b| (b.key, *b)).collect();
    let roots: Vec<&'a BlockRecord> = reference_keys(entities)
        .filter_map(|k| by_key.get(&k).copied())
        .chain(used.iter().copied())
        .collect();
    let mut mark: HashMap<usize, Mark> = HashMap::new();
    let mut back_edges = BackEdges::new();
    let mut order = Vec::with_capacity(used.len());

    for root in roots {
        if mark.contains_key(&root.key) {
            continue;
        }
        mark.insert(root.key, Mark::Open);
        // (ブロック, 次に見る中身の添字)
        let mut stack: Vec<(&'a BlockRecord, usize)> = vec![(root, 0)];
        while let Some(top) = stack.last_mut() {
            let block = top.0;
            let mut child = None;
            while let Some(e) = block.contents.entities.get(top.1) {
                top.1 += 1;
                let Some(rec) = e.shape.reference() else {
                    continue;
                };
                let Some(&inner) = by_key.get(&rec.key) else {
                    continue;
                };
                match mark.get(&rec.key) {
                    None => {
                        child = Some(inner);
                        break;
                    }
                    Some(Mark::Open) => {
                        back_edges.insert((block.key, rec.key));
                    }
                    Some(Mark::Done) => {}
                }
            }
            match child {
                Some(inner) => {
                    mark.insert(inner.key, Mark::Open);
                    stack.push((inner, 0));
                }
                None => {
                    mark.insert(block.key, Mark::Done);
                    order.push(block);
                    stack.pop();
                }
            }
        }
    }
    (order, back_edges)
}

/// レイヤ名 → ID。テーブルに無い名前は最初に使われた順に作る。
struct LayerMap {
    ids: HashMap<String, LayerId>,
    /// 凍結したレイヤ。
    frozen: HashSet<LayerId>,
}

impl LayerMap {
    fn new(doc: &mut Document, records: &[LayerRecord], looks: &mut Looks) -> Result<Self> {
        let mut map = Self {
            ids: HashMap::from([("0".to_owned(), LayerId::ZERO)]),
            frozen: HashSet::new(),
        };
        // 同じ名前のレコードが 2 つあれば 1 つのレイヤにまとめ、属性は後のものにする。
        for rec in records {
            let id = map.find_or_add(doc, &rec.name, rec.color)?;
            // レイヤレコードの属性（色・表示・ロック・線種）を対象レイヤへ適用する。
            let props = SetLayerProperties::new(id)
                .color(rec.color)
                .visible(rec.visible)
                .locked(rec.locked)
                .linetype(looks.count_layer(rec));
            doc.apply(Box::new(props))?;
            if rec.frozen {
                map.frozen.insert(id);
            } else {
                map.frozen.remove(&id);
            }
        }
        Ok(map)
    }

    /// 名前のレイヤ。無ければ作る（`AddLayer` は同じ名前があると断る）。
    fn find_or_add(&mut self, doc: &mut Document, name: &str, color: AciColor) -> Result<LayerId> {
        if let Some(id) = self.ids.get(name) {
            return Ok(*id);
        }
        doc.apply(Box::new(AddLayer::new(name, color)))?;
        let id = doc.layers().by_name(name).ok_or(CadError::LayerNotFound)?;
        self.ids.insert(name.to_owned(), id);
        Ok(id)
    }
}

/// 展開しているブロックを、置いた側の見た目。中身のうち、置いた側に従うものが引き継ぐ。
#[derive(Clone, Copy)]
struct Owner {
    /// レイヤの名前の番号。
    layer: usize,
    color: ColorSpec,
    /// 寸法か表か。
    is_picture: bool,
}

/// 中間表現の図形を `Entity` へ変換する。
struct Converter<'a> {
    table: &'a BlockTable<'a>,
    def_ids: &'a HashMap<usize, DefinitionId>,
    back_edges: &'a BackEdges,
    reaches: &'a Reaches,
    placements: &'a Placements,
    /// 図形のレイヤと、その色（[`Parsed::layer_names`] の順）。
    layers: &'a [(LayerId, AciColor)],
    /// 凍結したレイヤ。
    frozen: &'a HashSet<LayerId>,
    /// 展開しているいちばん内側の参照。展開の外では `None`。
    owner: Option<Owner>,
    limits: Limits,
    log: &'a mut Log,
}

impl Converter<'_> {
    /// `raws` を `m`（ブロック座標 → 出力先の座標）で写して `out` に積む。
    ///
    /// `stack` は中身を読んでいるブロックの番号（外側が先）。`in_expansion` は
    /// 縦横別倍率の展開の内側か（警告をファイル上の件数で数えるため。[`Log`]）。
    fn convert_all(
        &mut self,
        raws: &[RawEntity],
        m: Affine,
        stack: &mut Vec<usize>,
        in_expansion: bool,
        out: &mut Vec<Entity>,
    ) {
        let mut rest = raws;
        while let [raw, others @ ..] = rest {
            rest = others;
            if let RawShape::Picture(rec, Some(proposal)) = &raw.shape {
                // 展開の中は、絵を引き伸ばしたとおりの線と文字にする。
                if !in_expansion {
                    if let Some(entity) = self.dimension(rec, proposal, raw, stack) {
                        self.log.dimensions.insert(raw);
                        out.push(entity);
                        continue;
                    }
                }
            }
            let geoms = match &raw.shape {
                RawShape::Geom(geom) => std::slice::from_ref(geom),
                RawShape::Lines(lines) => lines,
                RawShape::Insert(rec) | RawShape::Picture(rec, _) => {
                    let before = out.len();
                    let hits_before = self.log.hits;
                    let mut place = |this: &mut Self| {
                        this.convert_insert(rec, raw, m, stack, in_expansion, out);
                    };
                    let has_room = if in_expansion {
                        self.count_at_least_one(place)
                    } else {
                        place(self);
                        true
                    };
                    if in_expansion && matches!(raw.shape, RawShape::Picture(_, Some(_))) {
                        let is_drawn = out.len() > before;
                        *self.log.stretched.entry(raw).or_default() |= is_drawn;
                    }
                    if !has_room {
                        return;
                    }
                    // 属性は、ブロックの中身と同じに、置いた側のレイヤと色に従う。
                    let (attributes, others) = others.split_at(raw.followers);
                    rest = others;
                    let is_placed = out.len() > before;
                    let (layer, color) = self.look(raw);
                    let outside = self.owner.replace(Owner {
                        layer,
                        color,
                        is_picture: false,
                    });
                    self.convert_all(attributes, m, stack, in_expansion, out);
                    if rec.items() > 1 && is_placed {
                        self.repeat_attributes(attributes, rec, m, out);
                    }
                    self.owner = outside;
                    if !in_expansion {
                        self.log.count_expansion(hits_before);
                    }
                    continue;
                }
            };
            for g in geoms {
                if in_expansion && !self.take_expansion_budget() {
                    return;
                }
                let geom = if m == Affine::IDENTITY {
                    Some(g.clone())
                } else {
                    transform_geometry(g, m)
                };
                match geom {
                    Some(geom) => {
                        if in_expansion {
                            // 写すと頂点が増えるので、写した後の形で数える。
                            self.log.expanded_entities += extra_weight(&geom);
                        }
                        out.push(self.entity(geom, raw));
                    }
                    // 写さない（恒等の）ときは必ず `Some` なので、ここは展開の中だけ。
                    None => self.log.hits.degenerate += 1,
                }
            }
        }
    }

    /// 並べた参照（MINSERT）の属性を、2 つ目からのマスにも出す。1 つ目のマスのぶんは、ファイルにある。
    ///
    /// 出せなかったものは、展開の中と同じに記録する（[`ExpansionHits`]）。
    fn repeat_attributes(
        &mut self,
        attributes: &[RawEntity],
        rec: &InsertRecord,
        m: Affine,
        out: &mut Vec<Entity>,
    ) {
        for offset in rec.offsets().skip(1) {
            let moved = m * Affine::translation(rec.xform(Point2::ORIGIN).step(offset));
            for raw in attributes {
                let RawShape::Geom(geom) = &raw.shape else {
                    continue;
                };
                if !self.take_expansion_budget() {
                    return;
                }
                let Some(geom) = transform_geometry(geom, moved) else {
                    self.log.hits.degenerate += 1;
                    continue;
                };
                self.log.expanded_entities += extra_weight(&geom);
                out.push(self.entity(geom, raw));
            }
        }
    }

    /// 展開と MINSERT で、あといくつ図形を増やせるか。
    fn expansion_budget(&self) -> usize {
        let used = self.log.expanded_entities;
        self.limits.max_expanded.saturating_sub(used)
    }

    /// 展開と MINSERT で図形を 1 つ増やしてよいか。上限に達していれば記録して `false`。
    fn take_expansion_budget(&mut self) -> bool {
        if self.expansion_budget() == 0 {
            self.log.hits.budget += 1;
            return false;
        }
        self.log.expanded_entities += 1;
        true
    }

    /// 展開の中で `place` を行い、図形が増えなくても 1 個と数える。上限に達していれば `false`。
    ///
    /// 数えないと、図形の無いブロックを並べた入れ子を、上限に当たらないままたどり続ける。
    fn count_at_least_one(&mut self, place: impl FnOnce(&mut Self)) -> bool {
        let before = self.log.expanded_entities;
        place(self);
        self.log.expanded_entities > before || self.take_expansion_budget()
    }

    fn entity(&self, geom: Geometry, raw: &RawEntity) -> Entity {
        let (layer, color) = self.look(raw);
        let mut e = Entity::new(geom, self.layers[layer].0);
        e.color = color;
        e
    }

    /// 図形のレイヤ（の番号）と色。展開しているあいだは、置いた側に従うぶんを、置いた側のものにする。
    ///
    /// 置いた側のレイヤが凍結なら、中身と属性は、どのレイヤのものでも隠れる。同じレイヤに入れて一緒に隠し、レイヤを
    /// 表示したときに元の色で出るようにする（ADR-0080 決定 4）。
    fn look(&self, raw: &RawEntity) -> (usize, ColorSpec) {
        let Some(owner) = self.owner else {
            return (raw.layer, raw.color);
        };
        let is_on_zero = self.layers[raw.layer].0 == LayerId::ZERO;
        let is_frozen = self.frozen.contains(&self.layers[owner.layer].0);
        let layer = if is_on_zero || is_frozen {
            owner.layer
        } else {
            raw.layer
        };
        let color = match raw.color {
            ColorSpec::Aci(_) => raw.color,
            // BYBLOCK。置いた側の色が、置いた側のレイヤの色のときは、中身も同じレイヤなら従ったままでよい。
            _ if raw.looks.is_byblock => match owner.color {
                ColorSpec::ByLayer if layer != owner.layer => {
                    ColorSpec::Aci(self.layers[owner.layer].1)
                }
                color => color,
            },
            // レイヤ 0 の中身の色は、DXF の決まりでは、置いた側のレイヤの色。ブロック参照では、相似に置いた
            // 隣のインスタンスと同じ色になるように、置いた側の色にする（ADR-0077）。
            ColorSpec::ByLayer if is_on_zero && !owner.is_picture => owner.color,
            ColorSpec::ByLayer if !is_on_zero && layer != raw.layer => {
                ColorSpec::Aci(self.layers[raw.layer].1)
            }
            ColorSpec::ByLayer => ColorSpec::ByLayer,
        };
        (layer, color)
    }

    /// `INSERT` 1 件（MINSERT なら全部のマス）か、絵がブロックにある図形 1 件を変換する。
    fn convert_insert(
        &mut self,
        rec: &InsertRecord,
        raw: &RawEntity,
        m: Affine,
        stack: &mut Vec<usize>,
        in_expansion: bool,
        out: &mut Vec<Entity>,
    ) {
        // ファイル上の問題（参照先・倍率・個数）は、定義の中身を入れるときか図面の図形を
        // 読むときに 1 回だけ数える。展開の中で同じ INSERT に出会っても数えない（[`Log`]）。
        // ただし、寸法や表の絵のブロックは定義にならないので、絵を読むたびに、欠けたことだけを数える。
        let count = !in_expansion;
        let is_picture = matches!(raw.shape, RawShape::Picture(..));
        let is_in_picture = in_expansion && self.owner.is_some_and(|owner| owner.is_picture);
        let missing_before = self.log.hits.missing;
        self.log.hits.missing += usize::from(is_in_picture);
        let before = out.len();
        let key = rec.key;
        let Some(block) = self.table.blocks.get(&key).copied() else {
            if count {
                if is_picture {
                    self.log.tally.unread.add(raw.kind);
                } else if self.table.layouts.contains(&key) {
                    self.log.layout_refs += 1;
                } else {
                    self.log.undefined.add(&rec.block);
                }
            }
            return;
        };
        if is_xref(block) {
            if count {
                self.log.xrefs.add(&block.name);
            }
            return;
        }
        // 循環を作る参照（`dependency_order` が見つけた後退辺）。いま中身を読んでいる
        // ブロック（定義の中身でも展開の中でも、スタックの一番上）からの参照で判定する。
        // 後退辺を落とした残りは輪にならないので、置くときに確かめ直さない（1 個置くたびに参照先の
        // 中身をたどると、並べる数の掛け算になり、300 バイトの DXF で 1 分かかった）。
        if let Some(current) = stack.last() {
            if self.back_edges.contains(&(*current, key)) {
                if count {
                    self.log.cycles.add(&block.name);
                }
                return;
            }
        }
        let contents = self.reaches.of(key).unwrap_or(0.0);
        if !is_point_sound(block.base) || !is_insert_sound(rec, contents) {
            if count {
                self.log.tally.broken.add(raw.kind);
            }
            return;
        }
        if is_zero_len(rec.sx) || is_zero_len(rec.sy) {
            if count {
                self.log.degenerate_inserts += 1;
            }
            return;
        }
        let items = rec.items();
        if items > MAX_MINSERT_ITEMS {
            if count {
                self.log.too_many_items += 1;
            }
            return;
        }
        // 1 個だけの参照は、ファイルに書いてある数より増えないので、上限に数えない。
        let is_copied = in_expansion || items > 1;
        // 途中まで並べると、欠けていることに気づきにくい。収まらないものは、全部読まない。
        // （展開の中では、入れ子を早く止めるために、上限まで並べて打ち切る。）
        if count && is_copied && items > self.expansion_budget() {
            self.log.over_limit += 1;
            return;
        }

        // ここまで来れば、参照先は読める。
        self.log.hits.missing = missing_before;

        let xform = rec.xform(block.base);
        let def_id = self.def_ids.get(&key).copied();
        let mut expanded = false;
        let mut degenerate = false;

        // 倍率と向きはどのマスも同じなので、置き方は 1 回だけ決める。
        match ((m * xform.matrix(Vec2::ZERO)).shape(), def_id) {
            (Shape::Degenerate, _) => degenerate = true,
            (Shape::Similar { .. }, Some(id)) if !is_picture => {
                for offset in rec.offsets() {
                    let Some(placement) = (m * xform.matrix(offset)).placement(block.base) else {
                        degenerate = true;
                        break;
                    };
                    if is_copied && !self.take_expansion_budget() {
                        break;
                    }
                    let inst = Geometry::Instance(Instance::new(id, placement));
                    out.push(self.entity(inst, raw));
                }
            }
            // 縦横の倍率が違うか、寸法や表の絵。中身を写して展開する。
            _ if stack.len() >= MAX_NESTING_DEPTH => self.log.hits.too_deep += 1,
            _ => {
                if is_picture {
                    let Tally {
                        broken,
                        oblique,
                        too_many,
                        ..
                    } = &block.contents.tally;
                    self.log.hits.missing += broken.count() + oblique.count() + too_many.count();
                }
                stack.push(key);
                let (layer, color) = self.look(raw);
                let outside = self.owner.replace(Owner {
                    layer,
                    color,
                    is_picture,
                });
                for offset in rec.offsets() {
                    let total = m * xform.matrix(offset);
                    let place = |this: &mut Self| {
                        this.convert_all(&block.contents.entities, total, stack, true, out);
                    };
                    if !self.count_at_least_one(place) {
                        break;
                    }
                    expanded = true;
                }
                self.owner = outside;
                stack.pop();
            }
        }

        if in_expansion {
            // 展開の中で行列が潰れたのは、展開でしか起きないこと（外側の INSERT で 1 回数える）。
            if degenerate {
                self.log.hits.degenerate += 1;
            }
            return;
        }
        if degenerate {
            self.log.degenerate_inserts += 1;
        }
        if is_picture {
            // 絵の中に線も文字も無いものは、出ていない。
            if out.len() == before {
                self.log.tally.unread.add(raw.kind);
            } else {
                self.log.tally.simplified.add(raw.kind);
                if self.log.hits.missing > missing_before {
                    self.log.incomplete.add(raw.kind);
                }
            }
        } else if expanded {
            self.log.expanded += 1;
        }
    }
}

/// 展開と MINSERT で増やす図形の数に、1 つに加えて数えるぶん。
fn extra_weight(geom: &Geometry) -> usize {
    match geom {
        Geometry::Polyline(p) => p.vertices.len() / VERTICES_PER_ENTITY,
        Geometry::Text(t) => t.content.len() / BYTES_PER_ENTITY,
        Geometry::Hatch(h) => {
            let vertices: usize = h.loops.iter().map(|l| l.vertices.len()).sum();
            let dashes: usize = match &h.fill {
                HatchFill::Solid => 0,
                HatchFill::Lines(lines) => lines.iter().map(|l| 1 + l.dashes.len()).sum(),
            };
            (vertices + dashes) / VERTICES_PER_ENTITY
        }
        _ => 0,
    }
}

impl InsertRecord {
    /// 並べる数。MINSERT でなければ 1。
    fn items(&self) -> usize {
        let items = u64::from(self.cols) * u64::from(self.rows);
        usize::try_from(items).unwrap_or(usize::MAX)
    }

    /// 基点が `base` のブロックを置く変換。
    fn xform(&self, base: Point2) -> InsertXform {
        InsertXform {
            base,
            insert: self.insert,
            sx: self.sx,
            sy: self.sy,
            rotation: self.rotation,
            mirror_ocs: self.mirror_ocs,
        }
    }

    /// 並べる所の、挿入点からのずれ（回転前）。
    fn offsets(&self) -> impl Iterator<Item = Vec2> + '_ {
        let along = |row| (0..self.cols).map(move |col| (col, row));
        (0..self.rows).flat_map(along).map(|(col, row)| {
            Vec2::new(
                f64::from(col) * self.col_spacing,
                f64::from(row) * self.row_spacing,
            )
        })
    }
}

/// 定義の基点。値が壊れていれば原点にする（そのブロックの参照は、置く所が決まらないので読まない）。
fn sound_base(block: &BlockRecord) -> Point2 {
    if is_point_sound(block.base) {
        block.base
    } else {
        Point2::ORIGIN
    }
}

/// 入れ子が [`MAX_NESTING_DEPTH`] 段を超える定義の数。
///
/// `component::resolve` はそれより深い部分を黙って描かない（無限再帰の歯止め）ので、
/// 読み込みの時点で警告しておく。`order` は内側が先の順。
fn count_too_deep(defs: &DefinitionTable, order: &[DefinitionId]) -> usize {
    let mut depth: HashMap<DefinitionId, usize> = HashMap::new();
    for &id in order {
        let Some(def) = defs.get(id) else {
            continue;
        };
        let inner = def
            .entities
            .iter()
            .filter_map(|e| match &e.geom {
                Geometry::Instance(i) => depth.get(&i.definition).copied(),
                _ => None,
            })
            .max()
            .unwrap_or(0);
        depth.insert(id, inner + 1);
    }
    depth.values().filter(|&&d| d > MAX_NESTING_DEPTH).count()
}

/// パース結果から実際の [`Document`] を、コマンド経由でのみ組み立てる。
///
/// `Document` のフィールドは private で、変更経路は [`Command`](crate::Command) しかない
/// （`cad-core` 全体の不変条件）。読み込みも例外ではなく、`AddLayer` /
/// `SetLayerProperties` / `DefineComponent` / `SetDefinitionContents` / `AddEntities` /
/// `CreateGroup` を順に適用してから [`Document::clear_history`] で Undo 履歴を消し、
/// まっさらな「開いた直後」の状態に整える。
pub(super) fn build_document(parsed: Parsed, limits: Limits) -> Result<ReadReport> {
    let mut doc = Document::new();
    let mut log = Log {
        looks: Looks::new(parsed.linetypes),
        ..Log::default()
    };
    log.tally.absorb(&parsed.model.tally);

    let table = BlockTable::new(&parsed.blocks, &mut log);
    let mut entity_records = parsed.model.entities;
    // モデル空間に見える形が無ければ、空の図面を見せるより、用紙の図形を見せる。
    log.shows_paper = !table.has_shape(&entity_records) && table.has_shape(&parsed.paper.entities);
    if log.shows_paper {
        log.tally.absorb(&parsed.paper.tally);
        entity_records.extend(parsed.paper.entities);
    } else {
        log.layouts.absorb(&parsed.paper.kinds());
    }

    let [defined, used] = table.to_use(&parsed.blocks, &entity_records);
    for b in &defined {
        log.tally.absorb(&b.contents.tally);
    }

    let mut layers = LayerMap::new(&mut doc, &parsed.layers, &mut log.looks)?;
    let mut layer_ids = vec![None; parsed.layer_names.len()];
    let in_blocks = used.iter().flat_map(|b| &b.contents.entities);
    for raw in entity_records.iter().chain(in_blocks) {
        if layer_ids[raw.layer].is_none() {
            // 図形が参照しているのに、テーブルに無いレイヤは作る。
            let name = &parsed.layer_names[raw.layer];
            layer_ids[raw.layer] = Some(layers.find_or_add(&mut doc, name, AciColor::WHITE)?);
        }
    }
    let in_blocks = defined.iter().flat_map(|b| &b.contents.entities);
    let in_drawing = entity_records.iter().map(|raw| (raw, false));
    // この後ろに続く、ブロック参照の属性の数。
    let mut attributes = 0;
    for (raw, is_in_block) in in_drawing.chain(in_blocks.map(|raw| (raw, true))) {
        let layer = &parsed.layer_names[raw.layer];
        // 属性と、ブロックの中のレイヤ 0 の図形は、置いた側の色で描く（[`Converter::look`]・
        // [`crate::component::shown_parts`]）。
        let is_byblock_shown = attributes > 0 || is_in_block && layer == "0";
        attributes = match &raw.shape {
            RawShape::Insert(_) | RawShape::Picture(..) => raw.followers,
            _ => attributes.saturating_sub(1),
        };
        log.looks.count(&raw.looks, layer, is_byblock_shown);
        let is_clipped = || parsed.objects.clipped.contains(&raw.handle);
        log.clipped += usize::from(matches!(raw.shape, RawShape::Insert(_)) && is_clipped());
    }
    if !parsed.objects.groups.is_empty() {
        let read: HashSet<Handle> = entity_records.iter().map(|raw| raw.handle).collect();
        let is_group = |members: &&Vec<Handle>| {
            let left = members.iter().filter(|h| **h != 0 && read.contains(h));
            left.count() > 1
        };
        log.groups = parsed.objects.groups.iter().filter(is_group).count();
    }
    let layer_ids: Vec<(LayerId, AciColor)> = layer_ids
        .into_iter()
        .map(|id| {
            // 図面に使わないブロックのレイヤは、作っていない。
            let id = id.unwrap_or(LayerId::ZERO);
            let layer = doc.layers().get(id);
            (id, layer.map_or(AciColor::WHITE, |l| l.color))
        })
        .collect();

    // 1. 定義の器（中身は空）を先に全部作る。前方参照があっても ID が引けるように。
    let mut def_ids: HashMap<usize, DefinitionId> = HashMap::new();
    for b in &defined {
        doc.apply(Box::new(DefineComponent::new(
            COMMAND_NAME,
            b.name.clone(),
            sound_base(b),
            Vec::new(),
        )))?;
        let id = doc
            .definitions()
            .by_name(&b.name)
            .ok_or(CadError::DefinitionNotFound)?;
        def_ids.insert(b.key, id);
    }

    let (order, back_edges) = dependency_order(&used, &entity_records);
    for (parent, inner) in &back_edges {
        // 定義の中の参照は、中身を入れるときに数える。
        if !def_ids.contains_key(parent) {
            log.cycles.add(&table.blocks[inner].name);
        }
    }
    let reaches = Reaches::new(&order);
    let placements = dimension::placements(&table, &entity_records, &order);

    // 2. 図面の図形を先に変換する。展開の上限（`Limits::max_expanded`）を図面全体で分け合うので、
    //    **目に見える図面の図形に先に回す**（定義の中身を先にすると、入れ子の深いファイルで
    //    上限を定義が使い切り、図面に何も出なくなる）。変換は定義の ID だけを使い、中身は
    //    見ないので、この順で問題ない。
    let mut converter = Converter {
        table: &table,
        def_ids: &def_ids,
        back_edges: &back_edges,
        reaches: &reaches,
        placements: &placements,
        layers: &layer_ids,
        frozen: &layers.frozen,
        owner: None,
        limits,
        log: &mut log,
    };
    let mut entities = Vec::with_capacity(entity_records.len());
    let mut groups = Vec::new();
    let mut rest = &entity_records[..];
    while let [raw, ..] = rest {
        let first = entities.len();
        let (one, others) = rest.split_at(1 + raw.followers);
        rest = others;
        converter.convert_all(one, Affine::IDENTITY, &mut Vec::new(), false, &mut entities);
        let name = if raw.followers > 0 {
            Some("部品")
        } else {
            shapes::group_name(raw.kind)
        };
        if let Some(name) = name.filter(|_| entities.len() - first > 1) {
            groups.push((name, first..entities.len()));
        }
    }

    // 3. 内側が先の順に中身を入れる。循環になる参照は Converter が飛ばす。
    let mut order_ids = Vec::with_capacity(order.len());
    for b in order {
        let Some(&id) = def_ids.get(&b.key) else {
            continue;
        };
        let mut contents = Vec::new();
        converter.convert_all(
            &b.contents.entities,
            Affine::IDENTITY,
            &mut vec![b.key],
            false,
            &mut contents,
        );
        doc.apply(Box::new(SetDefinitionContents::new(
            COMMAND_NAME,
            id,
            sound_base(b),
            contents,
        )))?;
        order_ids.push(id);
    }

    log.count_stretched();

    // これから置く寸法も、開いた図面の寸法と同じ見た目にする。
    if let Some(style) = dimension::most_used_style(&entities) {
        let dim_style = Some(style);
        let settings = SetDrawingSettings::new(COMMAND_NAME, DrawingSettings { dim_style });
        doc.apply(Box::new(settings))?;
    }

    // 4. 図面の図形を入れる（定義の中身が揃った後）。
    if !entities.is_empty() {
        doc.apply(Box::new(AddEntities::many(COMMAND_NAME, entities)))?;
    }
    // まっさらな図面に 1 回で入れた直後なので、ID の並びは、入れた順と同じ。
    let ids: Vec<EntityId> = doc.entities().ids().collect();
    let mut numbers: HashMap<&str, usize> = HashMap::new();
    for (name, members) in groups {
        let number = numbers.entry(name).or_default();
        *number += 1;
        let name = format!("{name}{number}");
        let group = CreateGroup::new(COMMAND_NAME, name, ids[members].to_vec());
        doc.apply(Box::new(group))?;
    }

    log.deep_definitions = count_too_deep(doc.definitions(), &order_ids);

    let current = parsed.current_layer.as_deref();
    let current = current.and_then(|name| {
        let layers = doc.layers();
        // DXF のレイヤ名は大文字・小文字を区別しない。ymcad は区別するので、同じ書き方のものを先に探す。
        let is_same = |other: &str| other.to_uppercase() == name.to_uppercase();
        let any_case = || layers.iter().find(|(_, l)| is_same(&l.name));
        layers.by_name(name).or_else(|| Some(any_case()?.0))
    });
    let current = doc.layers().current_on_open(current);
    doc.set_current_layer(current)?;

    // 開いた直後のファイルは Undo 履歴を持たず、未保存扱いにもしない。
    doc.clear_history();
    doc.mark_saved(None);

    let mut unread = log.tally.left_out();
    unread.absorb(&log.layouts);
    Ok(ReadReport {
        document: doc,
        warnings: log.warnings(),
        lost: log.lost(),
        unread: unread.into_map(),
    })
}

#[cfg(test)]
mod tests {
    use super::super::{read_with_limits, ReadReport};
    use super::Limits;
    use crate::entity::Geometry;

    /// 増やす図形の上限だけを、`max_expanded` にしたもの。
    fn few(max_expanded: usize) -> Limits {
        Limits {
            max_expanded,
            ..Limits::DEFAULT
        }
    }

    fn g(code: i32, v: impl std::fmt::Display) -> String {
        format!("{code}\n{v}\n")
    }

    fn line(x: f64) -> String {
        g(0, "LINE") + &g(8, "0") + &g(10, x) + &g(20, 0.0) + &g(11, x) + &g(21, 1.0)
    }

    /// 縦横別倍率（2, 1）の INSERT。
    fn stretched_insert(name: &str, x: f64) -> String {
        g(0, "INSERT")
            + &g(8, "0")
            + &g(2, name)
            + &g(10, x)
            + &g(20, 0.0)
            + &g(41, 2.0)
            + &g(42, 1.0)
    }

    fn block(name: &str, body: &str) -> String {
        g(0, "BLOCK")
            + &g(8, "0")
            + &g(2, name)
            + &g(10, 0.0)
            + &g(20, 0.0)
            + body
            + &g(0, "ENDBLK")
    }

    fn dxf(blocks: &str, entities: &str) -> String {
        g(0, "SECTION")
            + &g(2, "BLOCKS")
            + blocks
            + &g(0, "ENDSEC")
            + &g(0, "SECTION")
            + &g(2, "ENTITIES")
            + entities
            + &g(0, "ENDSEC")
            + &g(0, "EOF")
    }

    /// 曲線が多すぎると、粗く近似したことと、読まなかったことを言う。使わないブロックの中身は数えない。
    #[test]
    fn many_curves_are_said_to_be_coarse_or_left_out() {
        let ellipse =
            |layer: &str| g(0, "ELLIPSE") + &g(8, layer) + &g(11, 9.0) + &g(21, 0.0) + &g(40, 0.5);
        let face =
            g(0, "3DFACE") + &g(10, 0) + &g(20, 0) + &g(11, 1) + &g(21, 0) + &g(12, 1) + &g(22, 1);
        let read = |fine_vertices, max_vertices| {
            let limits = Limits {
                fine_vertices,
                max_vertices,
                ..Limits::DEFAULT
            };
            let unused = block("*U1", &ellipse("0"));
            let text = dxf(&unused, &(ellipse("0") + &face.repeat(50) + &ellipse("0")));
            read_with_limits(&text, limits).expect("読める")
        };
        let coarse =
            "曲線が多いため、2 件は粗く近似しました（ずれは、曲線の大きさの 1000 分の 1 まで）";
        let over = "曲線が多すぎるため、楕円 2 件は読み込みませんでした";
        let has = |report: &ReadReport, line: &str| report.warnings.iter().any(|w| w == line);
        // 1 つ 100 頂点ほど。面の頂点は数えない。
        let plenty = read(300, usize::MAX);
        assert!(plenty.warnings.iter().all(|w| !w.starts_with("曲線が")));
        assert!(has(&read(50, usize::MAX), coarse));
        let left_out = read(50, 80);
        assert!(has(&left_out, over), "{:?}", left_out.warnings);
        assert_eq!(left_out.document.entities().len(), 50);
        assert_eq!(left_out.unread["ELLIPSE"], 2);
        let lost = left_out
            .lost
            .iter()
            .find(|l| l.name == "楕円")
            .expect("ある");
        assert!(lost.count == 2 && !lost.is_drawn, "{lost:?}");
    }

    /// 展開で作る図形は上限で止まり、打ち切った INSERT の数を警告する。
    #[test]
    fn expansion_stops_at_the_limit_and_warns() {
        let body: String = (0..5).map(|i| line(f64::from(i))).collect();
        let ents: String = (0..3)
            .map(|i| stretched_insert("E", 10.0 * f64::from(i)))
            .collect();
        let report = read_with_limits(&dxf(&block("E", &body), &ents), few(7)).expect("読める");
        assert_eq!(report.document.entities().len(), 7, "上限ちょうどで止まる");
        let w = report
            .warnings
            .iter()
            .find(|w| w.contains("打ち切り"))
            .unwrap_or_else(|| panic!("警告が無い: {:?}", report.warnings));
        // 2 個目は途中まで、3 個目は全部打ち切り。
        assert!(w.contains("2 件"), "{w}");
    }

    /// 頂点の多い図形は、上限を早く使う。図形の数だけを数えると、頂点の多い折れ線を並べた 700 バイトの
    /// DXF で、上限に届く前にメモリが尽きた。
    #[test]
    fn shapes_with_many_vertices_use_up_the_limit_sooner() {
        let limit = 1000;
        // 縦横の倍率が違う 100 個の格子を、10 件。図形の数だけなら、上限ちょうど。
        let grids = (minsert("E", 10) + &g(41, 2.0)).repeat(10);
        let placed = |shape: &str| -> Vec<usize> {
            let limits = few(limit);
            let text = dxf(&block("E", shape), &grids);
            let report = read_with_limits(&text, limits).expect("読める");
            let shapes = report.document.entities().iter();
            let vertices = shapes.map(|(_, e)| match &e.geom {
                Geometry::Polyline(p) => p.vertices.len(),
                other => panic!("折れ線のはず: {other:?}"),
            });
            vertices.collect()
        };
        let polyline = |count: i32, each: &str| {
            let vertices = (0..count).map(|n| g(10, n) + &g(20, n % 2) + each);
            g(0, "LWPOLYLINE") + &vertices.collect::<String>()
        };
        assert_eq!(placed(&polyline(15, "")).len(), limit);
        assert_eq!(placed(&polyline(16, "")).len(), limit / 2);
        // 円とふくらみは、写すと頂点が増える。写した後の数で数える。
        let circle = g(0, "CIRCLE") + &g(40, 1.0);
        for shape in [circle, polyline(10, &g(42, 1.0)), polyline(100, "")] {
            let placed = placed(&shape);
            let total: usize = placed.iter().sum();
            let most = super::VERTICES_PER_ENTITY * limit;
            // 最後の 1 つは、はみ出してよい。
            assert!((most / 2..=most + placed[0]).contains(&total), "{total}");
        }
    }

    /// 中身の長い文字も、上限を早く使う。
    #[test]
    fn long_texts_use_up_the_limit_sooner() {
        let label = g(0, "TEXT") + &g(40, 1.0) + &g(1, "x".repeat(super::BYTES_PER_ENTITY * 9));
        let text = dxf(&block("E", &label), &(minsert("E", 10) + &g(41, 2.0)));
        let report = read_with_limits(&text, few(200)).expect("読める");
        assert_eq!(report.document.entities().len(), 200 / 10);
        assert!(report.warnings.iter().any(|w| w.contains("打ち切り")));
    }

    /// 並べた参照の属性が上限で欠けたら、黙って捨てず、その参照 1 件として知らせる。
    #[test]
    fn attributes_of_an_array_past_the_limit_are_reported() {
        let attrib = g(0, "ATTRIB") + &g(40, 1.0) + &g(1, "A");
        let blocks = block("E", &line(0.0)) + &block("F", &line(0.0).repeat(2));
        let truncated = |ents: &str| {
            let report = read_with_limits(&dxf(&blocks, ents), few(150)).expect("読める");
            let lost: Vec<_> = report.lost.iter().map(|l| (&*l.name, l.count)).collect();
            assert!(lost.contains(&("ブロック参照", 1)), "{lost:?}");
            let count = |w: &&String| w.contains("など 1 件の展開を途中で打ち切り");
            assert_eq!(report.warnings.iter().filter(count).count(), 1);
            report.document.entities().len()
        };
        // 参照 100 個と、1 つ目のマスの属性と、残りの枠に収まる 50 個。
        assert_eq!(truncated(&(minsert("E", 10) + &attrib)), 100 + 1 + 50);
        // 中身の展開も打ち切ったときも、1 件。
        assert_eq!(
            truncated(&(minsert("F", 10) + &g(41, 2.0) + &attrib)),
            150 + 1
        );
    }

    /// 並べたものをさらに並べても、置くたびに参照先の中身をたどらない。たどると、並べる数の掛け算
    /// （この DXF で 100 億回）になって、このテストが終わらない。
    #[test]
    fn arrays_of_arrays_do_not_walk_the_contents_for_every_cell() {
        let grid = |name: &str| minsert(name, 10_000);
        let blocks = block("C", &line(0.0))
            + &block("B", &grid("C"))
            // 縦に 2 倍したものを横に 2 倍すると、形は元と同じなので、T には B がそのまま並ぶ。
            + &block("S", &(insert("B") + &g(42, 2.0)))
            + &block("T", &(grid("S") + &g(41, 2.0)));
        let text = dxf(&blocks, &insert("T"));
        let report = read_with_limits(&text, Limits::DEFAULT).expect("読める");
        let defs = report.document.definitions();
        let contents = |name| {
            let def = defs.by_name(name).and_then(|id| defs.get(id));
            def.expect("定義").entities.iter()
        };
        let is_instance = |e: &&crate::Entity| matches!(e.geom, Geometry::Instance(_));
        assert_eq!(contents("T").filter(is_instance).count(), 100_000);
    }

    /// 図形を増やすたびに、レイヤとブロックの名前を引き直さない。引き直すと、長い名前の長さとの掛け算
    /// （この DXF で 1000 億文字）になって、このテストが終わらない。
    #[test]
    fn long_names_are_not_looked_up_for_every_shape() {
        let long = "x".repeat(50_000);
        let on_long_layer = g(0, "LINE") + &g(8, &long) + &g(11, 1.0);
        let blocks = block(&long, &on_long_layer)
            + &block("ROW", &minsert(&long, 1000))
            + &block("GRID", &minsert("ROW", 10));
        let text = dxf(&blocks, &(insert("GRID") + &g(41, 2.0)));
        let report = read_with_limits(&text, Limits::DEFAULT).expect("読める");
        assert_eq!(report.document.entities().len(), 1_000_000);
    }

    /// 段ごとに掛け算で増える入れ子も、上限で早く止まる（中へ降りない）。
    #[test]
    fn nested_expansion_explosion_is_bounded() {
        // L0 は線分 1 本、Ln は L(n-1) を縦横別倍率で 3 個。L6 を 3 個置くと 3^7 = 2187 本になる。
        let mut blocks = block("L0", &line(0.0));
        for n in 1..=6 {
            let inner = format!("L{}", n - 1);
            let body: String = (0..3)
                .map(|i| stretched_insert(&inner, f64::from(i)))
                .collect();
            blocks += &block(&format!("L{n}"), &body);
        }
        let ents: String = (0..3)
            .map(|i| stretched_insert("L6", f64::from(i)))
            .collect();
        let limit = 50;
        let report = read_with_limits(&dxf(&blocks, &ents), few(limit)).expect("読める");
        // 図面の図形に先に回すので、図面には上限ちょうどの図形が出る
        // （定義の中身を先にすると、定義が上限を使い切って図面が空になる）。
        assert_eq!(report.document.entities().len(), limit);
        assert!(
            report.warnings.iter().any(|w| w.contains("打ち切り")),
            "{:?}",
            report.warnings
        );
    }

    fn insert(name: &str) -> String {
        g(0, "INSERT") + &g(2, name)
    }

    /// `columns` × 10 個を並べる MINSERT。
    fn minsert(name: &str, columns: usize) -> String {
        insert(name) + &g(70, columns) + &g(71, 10) + &g(44, 5.0) + &g(45, 5.0)
    }

    /// 1 件ずつなら少なくても、図面全体で並べる数が上限を超えるなら読まない（Issue #137）。
    #[test]
    fn minserts_share_one_limit_in_the_whole_drawing() {
        let blocks = block("E", &line(0.0)) + &block("OUTER", &minsert("E", 10));
        // 100 個 × 3 のうち 2 件と、残りの枠に収まる 40 個。1 個だけの参照は数えない。
        let ents = minsert("E", 10).repeat(3) + &minsert("E", 4) + &insert("E").repeat(300);
        let report = read_with_limits(&dxf(&blocks, &ents), few(250)).expect("読める");
        assert_eq!(report.document.entities().len(), 100 * 2 + 40 + 300);
        // 3 件目と、部品の中の 1 件。
        let expected = "図面全体で並べる図形が多すぎるため、MINSERT 2 件を読み込みませんでした";
        assert_eq!(report.warnings, [expected]);
        let lost: Vec<_> = report.lost.iter().map(|l| (&*l.name, l.count)).collect();
        assert_eq!(lost, [("ブロック参照", 2)]);
    }

    /// 展開の中では、何も置かない参照も 1 個と数える。数えないと、図形の無いブロックを並べた入れ子が、
    /// 上限に当たらず、いつまでも終わらない。
    #[test]
    fn references_that_place_nothing_count_in_an_expansion() {
        let is_cut = |blocks: &str, outermost: &str, max_expanded| {
            let text = dxf(blocks, &(insert(outermost) + &g(41, 2.0)));
            let report = read_with_limits(&text, few(max_expanded)).expect("読める");
            assert_eq!(report.document.entities().len(), 0);
            report.warnings.iter().any(|w| w.contains("打ち切り"))
        };
        let broken = block("E", &insert("NOT DEFINED").repeat(100));
        assert!(!is_cut(&broken, "E", 100));
        assert!(is_cut(&broken, "E", 99));

        // 空のブロックを 1 万個ずつ、8 段。
        let inner = |n: usize| minsert(&format!("L{}", n - 1), 1000);
        let nested = (1..=8).map(|n| block(&format!("L{n}"), &inner(n)));
        let nested = block("L0", "") + &nested.collect::<String>();
        assert!(is_cut(&nested, "L8", 20_000));
    }

    /// 既定の上限は実際の読み込みで使われ、普通の展開には当たらない。
    #[test]
    fn default_limit_is_large_enough_for_ordinary_files() {
        assert_eq!(Limits::DEFAULT.max_expanded, super::MAX_EXPANDED_ENTITIES);
        let body: String = (0..5).map(|i| line(f64::from(i))).collect();
        let report = read_with_limits(
            &dxf(&block("E", &body), &stretched_insert("E", 0.0)),
            Limits::DEFAULT,
        )
        .expect("読める");
        assert_eq!(report.document.entities().len(), 5);
        assert!(!report.warnings.iter().any(|w| w.contains("打ち切り")));
    }
}
