//! 対話的なコマンド（ツール）の枠組み。
//!
//! AutoCAD のコマンドは「プロンプトを出す → 点やオプションを受け取る →
//! 図形を作る」という多段の対話になる。その状態機械を [`Tool`] として表す。
//!
//! # 責務の分け方
//!
//! - [`Tool`] は **入力を溜めて、確定したら [`Command`] を組み立てて返す**だけ。
//!   図面を直接いじらない。適用は `Document::apply` の仕事。
//! - 確定前のラバーバンドは [`Tool::preview`] が返す。これは
//!   **`Document` に入らない派生データ**で、Undo の対象にもならない。
//!   「途中の図形をとりあえず図面に入れて後で消す」ことは絶対にしない
//!   （Undo 履歴が汚れ、`EditCtx` を唯一の変更経路にした意味が失われる）。

pub mod align;
pub mod arc;
pub mod area;
pub mod array;
pub mod break_at;
pub mod circle;
pub mod component;
pub mod dimension;
pub mod draw;
pub mod edit;
pub mod entity_preview;
pub mod grip;
pub mod hatch;
pub mod join;
pub mod layer;
pub mod lengthen;
pub mod list;
pub mod match_props;
pub mod measure;
pub mod offset;
pub mod param;
pub mod paste;
pub mod polygon;
pub mod rectangle;
mod reference;
mod row;
pub mod similar;
pub mod text;
pub mod view;

use std::collections::BTreeSet;

use cad_core::command::Picked;
use cad_core::dimension::TextPlace;
use cad_core::geom::{Aabb, Gap, Line, OffsetCorner, Point2, Vec2};
use cad_core::snap::{SnapBase, SnapKind};
use cad_core::{Command, DefinitionId, Document, Entity, EntityId, Geometry, LayerId};

use crate::cmdline::dimension::DimKind;
use crate::enclosed::{Enclosed, Tinted};
use crate::file_ops::FileAction;
use crate::hatch_patterns::HatchSettings;
use crate::input::ViewAction;
use crate::selection::Selection;
use crate::shortcuts;

pub use entity_preview::{EntityPreview, PreviewCtx};

/// ツールに渡す 1 手ぶんの入力。
#[derive(Clone, Debug, PartialEq)]
pub enum StepInput {
    /// 点が指定された（クリック、または座標の直接入力）。
    Point(Point2),
    /// オプションや文字列が入力された（`C`、`D`、`2P` など）。大文字化済み。
    Word(String),
    /// 数値が入力された（半径など）。
    Number(f64),
    /// 空のまま確定された（コマンドの終了を意味することが多い）。
    Enter,
    /// 選択が確定した。
    ///
    /// [`Tool::wants_selection`] が真のツールにだけ送られる。
    /// これを受け取った時点で `ctx.selection` に対象が入っている。
    SelectionReady,
    /// 図形が指された。
    ///
    /// [`Tool::wants_entity`] が真のときだけ送られる。
    /// TRIM / EXTEND / FILLET のように「どの図形の、どのあたり」を指す必要が
    /// あるコマンドのために、拾った図形と実際にクリックされた点の両方を渡す。
    Entity { id: EntityId, at: Point2 },
}

/// ツールが 1 手を処理した結果。
#[derive(Debug)]
pub enum StepOutcome {
    /// まだ入力を待つ。
    Continue,
    /// まだ入力を待ち、1 行知らせる（灰色）。
    ContinueAndTell(String),
    /// 聞かれたことに 1 行答えて（ふつうの濃さ）、まだ入力を待つ（DIST）。
    Answer(String),
    /// 聞かれたことに 1 行答えて終わる（ID）。
    AnswerAndFinish(String),
    /// コマンドを適用して終了する。
    Apply(Box<dyn Command>),
    /// コマンドを適用して終了し、適用できたら 1 行知らせる（灰色）。
    ApplyAndTell(Box<dyn Command>, String),
    /// コマンドを適用して終了し、適用できたら、できなかった分を知らせる（警告の色。カーソルのそばにも出す）。
    ApplyAndWarn(Box<dyn Command>, String),
    /// コマンドを適用して、同じツールのまま入力を続ける。
    ///
    /// LINE の各セグメントや COPY の複数回コピーで使う。
    ApplyAndContinue(Box<dyn Command>),
    /// [`Self::ApplyAndContinue`] に加えて、適用できたら、できなかった分を知らせる（[`Self::ApplyAndWarn`] と同じ）。
    ApplyContinueAndWarn(Box<dyn Command>, String),
    /// [`Self::ApplyAndContinue`] に加えて、適用できたら 1 行知らせる（灰色）。
    ApplyContinueAndTell(Box<dyn Command>, String),
    /// ビュー操作を行って終了する（ZOOM・PAN）。
    View(ViewAction),
    /// 何も適用せずに終了する。
    ///
    /// 空の `Enter` への答えなら、描きかけの途中では終わらない（`Session::finish_by_enter`）。
    Finish,
    /// 入力を受け付けず、メッセージを出して同じ状態のまま待つ。
    Reject(String),
    /// 何も適用せず、エラーを出して終了する（前提が崩れて続けられないとき。
    /// グリップ編集で、掴んだ後に図面が変わっていた場合など）。
    Abort(String),
    /// コマンド間で覚える設定を更新し、同じツールのまま入力を続ける。
    Setting(ToolSettings),
    /// コマンドを適用し、できたら設定も覚えて、同じツールのまま入力を続ける（OFFSET・TEXT）。
    ///
    /// 適用できなければ、設定は覚えない。打っていた文字は、入力欄ごと戻す（打った文字を捨てない）。
    ApplyAndRemember(Box<dyn Command>, ToolSettings),
    /// [`Self::ApplyAndRemember`] に加えて、適用できたら、できなかった `left` だけを選んだままにし（空なら選択は
    /// 変えない）、`note` を知らせる（警告の色。OFFSET）。
    ApplyRememberAndLeave {
        command: Box<dyn Command>,
        settings: ToolSettings,
        left: Vec<EntityId>,
        note: String,
    },
    /// [`Self::ApplyAndTell`] に加えて、適用できたら設定も覚える（ARRAY）。
    ApplyRememberAndFinish(Box<dyn Command>, ToolSettings, String),
    /// コマンドを適用して終了し、適用できたら 1 行知らせて、増えた図形を選ぶ（貼り付け）。
    ApplyAndSelect(Box<dyn Command>, String),
    /// 選んだ図形を、`base` を基点にしてクリップボードへ置いて終わる（`COPYBASE`）。
    Copy {
        /// 貼るときにカーソルに付く点。
        base: Point2,
    },
    /// 図面は変えずに、案内を 1 行出して終わる。
    Done(String),
    /// 図面は変えずに、図形を選択に足し、案内を 1 行出して終わる（SELECTSIMILAR）。
    Select(Vec<EntityId>, String),
    /// レイヤの表示かロックを切り替えて 1 行知らせる。`stays` なら、同じツールのまま続ける。
    SwitchLayers {
        command: Box<dyn Command>,
        note: String,
        stays: bool,
    },
    /// このレイヤだけを表示して終わる（`LAYISO`）。絞る前の表示は `Session` が覚える。
    IsolateLayers(BTreeSet<LayerId>),
    /// このレイヤを現在レイヤにして終わる（`LAYMCUR`）。
    MakeCurrentLayer(LayerId),
    /// このインスタンスの、コンポーネントの編集を始める（`EDITCOMP` 専用）。
    ///
    /// 図面への適用と編集セッションの組み立ては `EditSession::enter` が 1 か所で行う。
    /// コマンド名で分岐すると、名前を変えたときに静かに壊れる。
    EditComponent(EntityId),
}

/// ツールが図面を読むための文脈。
#[derive(Clone, Copy)]
pub struct ToolCtx<'a> {
    /// 図面（読み取り専用）。
    pub doc: &'a Document,
    /// 現在の選択。
    pub selection: &'a Selection,
    /// 新規作成する要素が入るレイヤ。
    pub layer: LayerId,
    /// 選択に使われた交差窓の矩形（モデル座標）。
    ///
    /// STRETCH が「どの点を動かすか」を決めるのに使う。
    /// AutoCAD は交差窓を複数回重ねられるので、1 つではなくスライスで持つ。
    /// クリックや窓選択だけで選ばれた場合は空になり、STRETCH は丸ごと移動になる。
    pub crossing_rects: &'a [Aabb],
    /// 選択のうち、交差窓で選んだ図形。残りは、個別に（クリックや窓選択で）選んだもの。
    pub crossed: &'a Selection,
    /// コマンド間で覚えておく設定（FILLET の半径など）。
    ///
    /// AutoCAD はこれらをシステム変数として保持し、次回起動時の既定値にする。
    /// `CommandKind::Tool` は引数を取らない関数ポインタなので生成時に渡せず、
    /// ツールは `ToolCtx` 経由で読む。書き戻しは [`StepOutcome::Setting`] で行う。
    pub settings: ToolSettings,
    /// コンポーネントの編集中ならそのセッション。
    ///
    /// 編集中は**定義の中身が実エンティティとして図面にある**ので、
    /// `BIND` がクリックで座標を指せる。
    pub editing: Option<&'a crate::editing::EditSession>,
    /// 高さを決めたことが無いときに使う、文字の高さ（[`text::first_height`]）。
    pub first_text_height: f64,
    /// 画面の 1px に当たる図面の長さ。
    pub px_len: f64,
    /// 入力欄に打ちかけの数値。数値でない・変換中なら `None`。
    ///
    /// 点では決められない値（INSERT の倍率）の仮の形を、確定する前に見せるのに使う。
    pub typed: Option<f64>,
    /// カーソルの位置（スナップなどの後）。作図領域の外なら `None`。
    ///
    /// 数値や空の `Enter` で、向きや側をカーソルから決めるのに使う。
    pub cursor: Option<Point2>,
    /// 描いた円弧と、その描き始めの点。
    pub drawn_from: &'a [(EntityId, Point2)],
    /// カーソルが吸い付いている点の種類。
    pub snapped: Option<SnapKind>,
    /// 指しているのが、2 点の中点（`M2P`）か。
    pub is_midpoint: bool,
    /// クリックしたら指すことになる図形と、その位置。
    ///
    /// ラバーバンドを、クリックした後の形で見せるのに使う（DIM）。
    pub pointed: Option<(EntityId, Point2)>,
    /// HATCH で次に塗る模様。
    pub hatch: HatchSettings,
    /// OFFSET の、最後に求めた形。
    pub offsets: &'a offset::OffsetCache,
    /// BREAK の、最後に求めた形。
    pub breaks: &'a break_at::BreakCache,
    /// 部品を枠だけで見せる境目の控え。
    pub frames: &'a dimension::FrameCache,
    /// カーソルの所の、囲まれた所（[`Tool::region_asked`]）。
    pub enclosed: &'a Enclosed,
    /// `Shift` を押しているか。
    pub shift: bool,
}

/// コマンド間で保持する設定。
///
/// AutoCAD の `FILLETRAD` / `CHAMFERA` / `CHAMFERB` に相当する。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ToolSettings {
    /// FILLET の半径。
    pub fillet_radius: f64,
    /// CHAMFER の 1 本目の距離。
    pub chamfer_d1: f64,
    /// CHAMFER の 2 本目の距離。
    pub chamfer_d2: f64,
    /// RECTANGLE の角丸の半径。0 なら角を丸めない。
    pub rectangle_radius: f64,
    /// POLYGON の辺の数。
    pub polygon_sides: u32,
    /// POLYGON を、円の外側に接する形にするか。
    pub polygon_circumscribed: bool,
    /// OFFSET の距離。0 なら、まだ決めていない。
    pub offset_distance: f64,
    /// OFFSET の角のつなぎ方。
    pub offset_corner: OffsetCorner,
    /// ARRAY の値。
    pub array: array::ArraySettings,
    /// JOIN で、離れていてもつなぐ幅。
    pub join_gap: f64,
    /// LENGTHEN で足す長さ。負なら縮める。
    pub lengthen_by: f64,
    /// LENGTHEN でそろえる、全体の長さ。
    pub lengthen_total: f64,
    /// 図形を動かしたとき、測っている寸法も一緒に動かすか。画面からは切り替えられない。
    pub dimensions_follow: bool,
    /// TEXT で次に置く文字の高さなど。
    pub text: text::TextSettings,
    /// これから付ける寸法の、文字の位置。図面が覚えているものの写しで、プロンプトに出すためだけに使う。
    pub dim_text_place: TextPlace,
}

impl Default for ToolSettings {
    fn default() -> Self {
        // AutoCAD の初期値は 0 だが、0 だと最初の実行が必ず失敗して分かりにくい。
        // すぐ試せるよう 10 から始める。矩形は、角が尖っているのがふつうの形なので 0。
        Self {
            fillet_radius: 10.0,
            chamfer_d1: 10.0,
            chamfer_d2: 10.0,
            rectangle_radius: 0.0,
            polygon_sides: 6,
            polygon_circumscribed: false,
            offset_distance: 0.0,
            offset_corner: OffsetCorner::default(),
            array: array::ArraySettings::default(),
            join_gap: 0.0,
            lengthen_by: 10.0,
            lengthen_total: 100.0,
            dimensions_follow: true,
            text: text::TextSettings::default(),
            dim_text_place: TextPlace::default(),
        }
    }
}

/// ロックしたレイヤの図形を指せるか（[`Tool::locked_shapes`]）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockedShapes {
    /// 指せない。
    Skip,
    /// 指せる。ふつうの図形と重なっていれば、ふつうの図形を先に拾う。
    Also,
    /// ロックしたものだけを指す。
    Only,
}

/// ツールの写しを作る。
///
/// `Session` が 1 手ごとの控えを取るのに使う（コマンドの途中の「1 手戻る」。ADR-0052）。
/// `Clone` は `dyn Tool` に使えない（自分の型を返すため）ので、箱に入れて返す形にしている。
/// **自分で実装しない。** ツールに `#[derive(Clone)]` を付ければ、下の実装で足りる。
/// 付け忘れると [`Tool`] を実装した所でコンパイルが通らないので、戻れないツールは作れない。
pub trait ToolClone {
    /// いまの状態の写し。
    fn clone_box(&self) -> Box<dyn Tool>;
}

impl<T: Tool + Clone + 'static> ToolClone for T {
    fn clone_box(&self) -> Box<dyn Tool> {
        Box::new(self.clone())
    }
}

/// 対話的コマンドの状態機械。
///
/// **状態は自分のフィールドだけに持つ**（`Rc<RefCell<..>>` などで外と共有しない）。
/// 「1 手戻る」は、手を渡す前の写し（[`ToolClone`]）に戻すだけで成り立たせている。
pub trait Tool: std::fmt::Debug + ToolClone {
    /// コマンド名（`"LINE"` など）。履歴表示と再実行に使う。
    fn name(&self) -> &'static str;

    /// いま表示すべきプロンプト（例: `線分の次の点を指定:`）。
    fn prompt(&self) -> String;

    /// 画面に出すプロンプト。`settings` は、いまの設定。
    ///
    /// ふつうは [`Self::prompt`] のまま。**前の回から引き継いだ設定で結果が変わるツール**が、その値を
    /// 見せるために書き換える（RECTANGLE の角丸の半径）。始めたときの値をツールに持たせてはいけない。
    /// 1 手戻ってもツールの状態しか戻らず設定は残る（ADR-0052）ので、見えている値と使われる値が食い違う。
    fn prompt_with(&self, _settings: &ToolSettings) -> String {
        self.prompt()
    }

    /// 描き始めの点。円弧の図形は描いた向きを持たないので、描き終えたときに `Session` が控える
    /// （[`ToolCtx::drawn_from`]）。
    fn drawn_from(&self) -> Option<Point2> {
        None
    }

    /// 空の `Enter` が、カーソルで向きや側を決めるか。画面下のボタンの上ではカーソルが無く、押しても必ず
    /// 断られるので、ボタンにしない。
    fn enter_needs_cursor(&self) -> bool {
        false
    }

    /// 図面の上のカーソル（吸い付く前）が動いた。打ちかけの文字や固定した値がある間は呼ばれない。
    fn follow(&mut self, _cursor: Point2) {}

    /// 相対座標入力（`@100,50`）の基準となる直前の点。
    fn last_point(&self) -> Option<Point2> {
        None
    }

    /// 垂線・接点のスナップの元になる点。既定は、直前の点から線を引いているとみなす。
    ///
    /// **できる図形が、指した点で相手に触れる**ように答える。円を引いているのに線の接点を渡すと、吸い付いた
    /// 点を通る円が相手と交わる（CIRCLE の半径）。
    fn snap_base(&self) -> Option<SnapBase> {
        self.last_point().map(SnapBase::from)
    }

    /// 寸法入力（長さ・角度での指定と直接距離入力）に参加するなら、その基点。
    ///
    /// `Some(base)` を返す間だけ、「次の点は base からの長さ・角度で指定できる」ことを
    /// 意味する。このとき数値 1 つの入力は **base からカーソル方向へその長さ** の点として
    /// [`StepInput::Point`] で届き、[`StepInput::Number`] にはならない。
    ///
    /// **数値に別の意味があるツールは参加しない**（ROTATE の角度、SCALE の倍率、
    /// CIRCLE の半径など）。参加しないツールでは数値の解釈は一切変わらない。
    /// 状態で切り替えてよい（LINE は 2 点目以降だけ参加する）。ADR-0036。
    fn dimension_base(&self) -> Option<Point2> {
        None
    }

    /// 寸法入力の欄の見せ方。
    fn dimension_kind(&self) -> DimKind {
        DimKind::default()
    }

    /// 寸法入力の欄に、点ではなく**値だけ**を入れさせるか（OFFSET の距離）。
    ///
    /// 真の間は欄が出て、打った値は [`StepInput::Number`] で届く。点を決める基点は無いので、
    /// [`Self::dimension_base`] は `None` のままにする。
    fn takes_distance(&self) -> bool {
        false
    }

    /// [`Self::takes_distance`] の欄に出す、いまの値。
    fn distance_now(&self, _cursor: Option<Point2>, _ctx: &ToolCtx<'_>) -> Option<f64> {
        None
    }

    /// 次の点が、寸法入力の基点を通る決まった向き（長さ 1）の線の上にだけあるなら、その向き。カーソルの位置は、
    /// 仮の形・欄の値・クリックのどれでも、その線に下ろした足にする（角を丸めた形の辺のグリップ）。
    fn moves_along(&self) -> Option<Vec2> {
        None
    }

    /// 直交モード（F8）・極トラッキング（F10）の基準点（ADR-0038）。
    ///
    /// 既定は寸法入力の基点、無ければ直前の点。寸法入力に参加しない
    /// ROTATE・MIRROR・XLINE なども、基準点からの向きで点を決めるので拘束を効かせる。
    /// **基準点からの向きに意味が無い点では `None` を返して外れる**
    /// （RECTANGLE の対角は水平・垂直にすると面積 0 になり、必ず断られる）。
    fn tracking_base(&self) -> Option<Point2> {
        self.dimension_base().or_else(|| self.last_point())
    }

    /// 指した点のうち、ここからの**長さだけ**を使う段階なら、その始まり（円の半径の中心など）。
    ///
    /// 向きは結果に効かないので、グリッドに合わせるときは、点でなくこの長さを間隔の倍数にする（ADR-0072）。
    fn length_from(&self, _to: Point2) -> Option<Point2> {
        None
    }

    /// ツールが次の手のために覚えている図形（FILLET の 1 本目など）。
    ///
    /// パネルの操作など、実行中のコマンドの外で図面が変わった後に `Session` が確かめ、
    /// どれかが削除・ロック・非表示になっていたらツールを中断する（ADR-0039）。
    /// 覚えたまま進むと、消えた ID を `Command` に渡したり、ロックされた図形を変えたりする。
    fn held_entities(&self) -> Vec<EntityId> {
        Vec::new()
    }

    /// いまは始められない理由と、次にすること。始められるなら `None`。
    ///
    /// `Session` がツールを走らせる 1 か所（`begin_tool`）で確かめるので、打っても、リボンや
    /// 右クリックのメニューからでも、空の Enter で繰り返しても、同じように断られる。
    fn refusal(&self, _ctx: &ToolCtx<'_>) -> Option<String> {
        None
    }

    /// いまの段階が、作図領域の点を受け取るか。受け取らなければ、スナップの印を出さない。
    fn takes_point(&self) -> bool {
        true
    }

    /// 点を、図形ではなく**見る範囲**を決めるのに使うか（ZOOM・PAN）。
    ///
    /// 真ならスナップを効かせない。図形の点に吸い付くと、囲んだつもりの窓からずれる。
    fn frames_view(&self) -> bool {
        false
    }

    /// 点を、線で囲まれた所を指すのに使うなら、その所の呼び名（HATCH の「塗る所」、AREA の「測る所」）。
    ///
    /// 名前があればスナップを効かせない（線に吸い付くと、どちら側か決まらない）。[`ToolCtx::enclosed`] が
    /// カーソルを追うのも、この間だけ。図形も指せるようにするなら [`Self::takes_shapes`] も真にする。
    fn region_asked(&self) -> Option<&'static str> {
        None
    }

    /// 塗りの模様（[`ToolCtx::hatch`]）を使うか。真の間、模様を選ぶ欄（`hatch_bar.rs`）が出る。
    fn uses_hatch_pattern(&self) -> bool {
        false
    }

    /// 薄く塗って見せる所。図形の下に描く。
    fn tints(&self, _cursor: Option<Point2>, _ctx: &ToolCtx<'_>) -> Vec<Tinted> {
        Vec::new()
    }

    /// `p` のクリックを、点として渡す前に断るなら、その理由。
    ///
    /// 打った座標には使わない。画面で近すぎて指し間違いと区別できないクリックだけを断る。
    fn click_refusal(&self, _p: Point2, _ctx: &ToolCtx<'_>) -> Option<String> {
        None
    }

    /// クリックを、点の位置ではなく**どちらの側か**にだけ使うか（距離が決まっている OFFSET）。
    ///
    /// 真の間はスナップを効かせない。元の線のすぐそばを指すと線の上の点へ吸い付き、側が決まらない。
    /// `typed` … 打ちかけか、`Tab` で固定した値。
    fn takes_side(&self, _settings: &ToolSettings, _typed: Option<f64>) -> bool {
        false
    }

    /// 打ちかけの数値があるときのクリックを、その数値の確定にするか。
    ///
    /// 打ちかけの数値を仮の形に映す段階で真にする。クリックした点を使うと、見えていた形と違うものに
    /// なり、打った数値は次の段階の入力に回ってしまう。値だけを聞く段階（[`Self::takes_point`] も
    /// [`Self::wants_entity`] も偽）では、偽のままでも値に決まる（`Session::click_confirms_typed`）。
    fn click_confirms_typed(&self) -> bool {
        false
    }

    /// 始める前の選択だけで済む 1 手があれば、その入力。`Session` が、始めたらすぐに渡す。
    ///
    /// 選んだ配置の中を編集したくて始めたのに、同じ配置をもう一度クリックさせない（EDITCOMP。Issue #142）。
    fn step_from_selection(&self, _ctx: &ToolCtx<'_>) -> Option<StepInput> {
        None
    }

    /// 開始時に選択を必要とするか（ERASE / MOVE / COPY）。
    fn wants_selection(&self) -> bool {
        false
    }

    /// 選択待ちの間に出すプロンプト。`None` なら、どのコマンドも同じもの。
    ///
    /// 選んだ図形そのものを変えるのでないコマンドが、何のために選ぶのかを言うために使う。
    fn selection_prompt(&self) -> Option<String> {
        None
    }

    /// クリックを「点」ではなく「図形の指定」として受け取りたいか。
    ///
    /// 真を返すと、キャンバスのクリックは [`StepInput::Entity`] になる。
    /// 図形が拾えなかったクリックは [`StepInput::Point`] のまま届くので、
    /// ツール側で「外した」ことを案内できる。
    ///
    /// TRIM / EXTEND / FILLET / CHAMFER のように、対象を選択フェーズではなく
    /// コマンド実行中に指すコマンドで使う。
    fn wants_entity(&self) -> bool {
        false
    }

    /// 図形を指す・選ぶ段階で、ふだんは指せない、ロックしたレイヤの図形をどうするか。
    fn locked_shapes(&self) -> LockedShapes {
        LockedShapes::Skip
    }

    /// 選択待ちで `ids` をクリックする前に、カーソルのそばで知らせること。
    fn selection_note(&self, _ids: &[EntityId], _doc: &Document) -> Option<String> {
        None
    }

    /// レイヤを絞っている間に始めたら、選ばせずに、絞る前の表示へ戻すか（LAYISO の 2 回目）。
    fn undoes_isolation(&self) -> bool {
        false
    }

    /// 点を待っている段階で、図形の途中のクリックを [`StepInput::Entity`] として受け取りたいか。
    ///
    /// 点と図形のどちらから始めてもよいツール（DIM）で使う。指した図形ごとに
    /// [`Self::takes_shape`] で決め、使わない図形なら [`StepInput::Point`] のまま届く。
    /// `typed` … 打ちかけか、`Tab` で固定した値。
    fn takes_shapes(&self, _typed: Option<f64>) -> bool {
        false
    }

    /// [`Self::takes_shapes`] の間に、点だけでは決まらず、どの図形かも要るか（BREAK）。スナップの種類を絞っても、
    /// 図形を指したことにする。
    fn needs_shape(&self) -> bool {
        false
    }

    /// [`Self::takes_shapes`] の間に、`at` で指した `entity` を図形として受け取るか。
    fn takes_shape(&self, _entity: &Entity, _at: Point2, _ctx: &ToolCtx<'_>) -> bool {
        false
    }

    /// [`Self::takes_shapes`] の間に、`snapped` に吸い付いているクリックでも、点より図形を先にするか。
    fn prefers_shape(&self, _snapped: SnapKind) -> bool {
        false
    }

    /// `id` を指しているクリックで、吸い付いた点を使うか。使わないなら、スナップの印を出さない。
    fn uses_snapped(&self, _id: EntityId, _ctx: &ToolCtx<'_>) -> bool {
        true
    }

    /// いま**生の文字列**を待っているか。
    ///
    /// 通常の入力は `Session::interpret` が座標・数値として解釈し、
    /// 残りを**大文字化して全角を正規化**した [`StepInput::Word`] にする。
    /// オプション（`C` / `2P`）にはこれが正しいが、
    /// **名前や式には有害**。`if` が `IF` になって式の予約語と合わなくなり、
    /// `データー` の長音が `-` に直されて名前が壊れる。
    ///
    /// これが `true` の間は、打った文字列がそのまま `Word` で届く。
    /// `wants_entity` と同じく**状態で切り替えてよい**
    /// （`COMPONENT` は基点のときは点、名前のときは生文字列）。
    fn wants_raw_text(&self) -> bool {
        false
    }

    /// 生の文字列を待つ段階に入ったとき、入力欄にはじめから入れておく文字。
    fn first_text(&self) -> Option<String> {
        None
    }

    /// 1 手ぶんの入力を処理する。
    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome;

    /// 適用して続けた手（[`StepOutcome::ApplyAndContinue`] など）で、図面に増えた図形を受け取る。
    fn placed(&mut self, _new: &[EntityId]) {}

    /// カーソル位置に応じたラバーバンド。`Document` には入らない。
    fn preview(&self, _cursor: Point2, _ctx: &ToolCtx<'_>) -> Vec<Geometry> {
        Vec::new()
    }

    /// ラバーバンドが、選択中の図形を平行移動しただけのものなら、その量。何万個もの写しを毎コマ作らずに済む
    /// （[`crate::render::draw_moving`]）。
    fn moves_selection_by(&self, _cursor: Point2) -> Option<Vec2> {
        None
    }

    /// ラバーバンドが代わりになる図形。見せている間は描かない（HATCH で模様を差し替えるとき）。
    fn replaced(&self, _ctx: &ToolCtx<'_>) -> Option<EntityId> {
        None
    }

    /// いま決めたら図面がどう変わるか。図形を指す段階の外での、[`Self::entity_preview`] に当たるもの
    /// （JOIN でつないだ形・BREAK で消える部分）。
    fn outcome(&self, _cursor: Option<Point2>, _ctx: &ToolCtx<'_>) -> Option<EntityPreview> {
        None
    }

    /// 線の端が離れている所。印を付けて見せる。
    fn gaps(&self) -> &[Gap] {
        &[]
    }

    /// 離れていた端のうち、いま決めたら埋まる所。[`Self::gaps`] と色を変えて見せる。
    fn bridged_gaps(&self) -> &[Gap] {
        &[]
    }

    /// ラバーバンドといっしょに点線で見せる、位置合わせの線。
    fn guides(&self, _cursor: Point2, _ctx: &ToolCtx<'_>) -> Vec<Line> {
        Vec::new()
    }

    /// 図面は変えずに、もう答えを出したか（DIST）。真なら、終えても「取り消し」とは言わない。
    fn has_answered(&self) -> bool {
        false
    }

    /// ラバーバンドの形を決めている、いまの値（`回転角 45°`）。カーソルのそばに出す。
    fn readout(&self, _cursor: Point2, _ctx: &ToolCtx<'_>) -> Option<String> {
        None
    }

    /// いま置き場所を聞いているコンポーネント。
    ///
    /// 置いても見えないものなら、置き場所を決めさせる前に、`Session` がそのことを言う（Issue #142）。
    fn about_to_place(&self) -> Option<DefinitionId> {
        None
    }

    /// 左ドラッグを、押した図形と横切った図形の指定（[`Self::trace`]）として受け取るか。
    ///
    /// [`Self::wants_entity`] の段階だけで効く。
    fn wants_trace(&self) -> bool {
        false
    }

    /// 左ドラッグを、囲んだ図形の指定（[`Self::window`]）として受け取るか（MATCHPROP）。
    ///
    /// [`Self::wants_entity`] の段階だけで効く。
    fn wants_window(&self) -> bool {
        false
    }

    /// 図形が囲まれた。[`Self::step`] と同じ 1 手。左から右なら入りきったもの、右から左なら掛かったものが
    /// 来る。何も入っていなければ空。[`Self::wants_window`] が真のときだけ呼ばれる。
    fn window(&mut self, _ids: &[EntityId], _ctx: &ToolCtx<'_>) -> StepOutcome {
        StepOutcome::Continue
    }

    /// 図形を横切ってなぞられた。[`Self::step`] と同じ 1 手。横切った図形と、それぞれの横切った所が来る。
    /// 何も横切らなければ空。[`Self::wants_trace`] が真のときだけ呼ばれる。
    fn trace(&mut self, _picked: Vec<Picked>, _ctx: &ToolCtx<'_>) -> StepOutcome {
        StepOutcome::Continue
    }

    /// いましていることの名前。`Shift` で働きが入れ替わるコマンドだけ、[`Self::name`] と違う。
    fn name_now(&self, _shift: bool) -> &'static str {
        self.name()
    }

    /// `Shift` を押している間だけ働きが変わるコマンドの、押している間のプロンプト。
    fn prompt_while_shift(&self) -> Option<String> {
        None
    }

    /// 図形を指す段階で、クリックのほかにマウスでできること（キー・何が起きるか）。ヒントに並べる。
    fn pointer_hints(&self, _shift: bool) -> &'static [(&'static str, &'static str)] {
        &[]
    }

    /// 使えるが、プロンプトの `[…]` には長くて書ききれないオプション（キー・何か）。ヒントにだけ並べる。
    fn option_hints(&self) -> &'static [(&'static str, &'static str)] {
        &[]
    }

    /// 図形を指す段階で、`id` を `at` でクリックしたら図面がどう変わるか（結果プレビュー）。
    ///
    /// `Session` が、クリックで拾われる図形（`Session::click_target` の `ClickTarget::Entity`。ホバーの
    /// 強調と同じもの）を渡す。**[`Self::step`] に `StepInput::Entity { id, at }` が来たときと同じ
    /// 結果**を、図面を変えずに返すこと。
    /// まだ何も変わらない（1 本目を指す段階など）なら `Ok(None)` で、強調だけが出る。
    /// 既定は `Ok(None)`（TRIM / EXTEND と、FILLET / CHAMFER の 2 本目が実装する。ADR-0043・0081）。
    ///
    /// # Errors
    ///
    /// クリックしても断られる理由。乗せたときに、カーソルのそばに出す。
    fn entity_preview(
        &self,
        _id: EntityId,
        _at: Point2,
        _ctx: &mut PreviewCtx<'_>,
    ) -> Result<Option<EntityPreview>, String> {
        Ok(None)
    }

    /// なぞり終えたら図面がどう変わるか。[`Self::entity_preview`] の、なぞったとき（[`Self::trace`]）の版。
    fn trace_preview(
        &self,
        _picked: &[Picked],
        _ctx: &mut PreviewCtx<'_>,
    ) -> Option<EntityPreview> {
        None
    }

    /// 図形を指す段階で、`id` の `at` をクリックする前に知らせること。できるが、思ったとおりとは限らないとき
    /// （収まらない角がある FILLET の `P`）。カーソルのそばに出す。
    fn entity_note(&self, _id: EntityId, _at: Point2, _ctx: &ToolCtx<'_>) -> Option<String> {
        None
    }

    /// 次の手のために覚えている図形の、指した部分（FILLET の 1 本目の辺）。画面で印を付けておく。
    ///
    /// 断られても 1 本目を覚えたままなので、印が無いと、次の組を始めたつもりのクリックが 2 本目になる。
    fn held_parts(&self, _ctx: &ToolCtx<'_>) -> Vec<Geometry> {
        Vec::new()
    }

    /// 途中でやめる（`Esc`）ときに図面へ残す分と、残したことの案内。既定は `None`（残すものが無い）。
    ///
    /// **確定するまで図面に入らないのに、途中まででも形になっている**ツールだけが返す（POLYLINE）。
    /// 引くたびに図面へ入る LINE は、やめても引いた分が残っているので要らない。
    fn keep_on_cancel(&self, _ctx: &ToolCtx<'_>) -> Option<(Box<dyn Command>, String)> {
        None
    }

    /// 描きかけのうち、もう引き終えた分。既定は `None`。
    ///
    /// カーソルが作図領域の外にある間も出し、自動保存の控えにも入れる。図面にはまだ入っていない分を持つ
    /// ツールだけが返す（POLYLINE）。
    fn drawn(&self) -> Option<Geometry> {
        None
    }

    /// 選んだグループを残したまま、一員を別の図形に置き換えるツールなら、その案内。既定は `None`。
    ///
    /// `Session` は適用の後に、増えた一員も選んでから案内する。残った一員だけが選ばれたままだと、
    /// 続けて動かしたときにグループが崩れる（ADR-0078）。
    fn note_for_groups(&self) -> Option<&'static str> {
        None
    }

    /// 途中でやめたときに、図面に残らなかったもの（打った文字など）があれば、その案内。
    fn note_on_cancel(&self) -> Option<&'static str> {
        None
    }

    /// いまの段階の点を、押した所 `from` から離した所 `to` までのドラッグ（枠の対角）でも受け取るなら、
    /// その枠の幅。
    fn box_width(&self, from: Point2, to: Point2, ctx: &ToolCtx<'_>) -> Option<f64> {
        let _ = (from, to, ctx);
        None
    }

    /// [`Self::box_width`] の枠のドラッグが始まった。`from` を 1 つ目の角にする。
    fn start_box(&mut self, from: Point2) {
        let _ = from;
    }

    /// オプションの値を聞いている段階か。`Esc` は、コマンドを終えずに 1 手だけ戻る。
    fn asks_option(&self) -> bool {
        false
    }

    /// 打った言葉を、大文字や半角に直さずに受け取るか。[`Self::wants_raw_text`] と違い、座標と数値は
    /// 読み取った値で受け取る。
    fn keeps_words_as_typed(&self) -> bool {
        false
    }

    /// `typed` を、割り算ではなく自分の書き方（寸法の尺度の `1/50`）で読む段階か。計算せずに
    /// そのまま [`StepInput::Word`] で受け取る。
    fn reads_ratio(&self, typed: &str) -> bool {
        let _ = typed;
        false
    }

    /// 文字を打っている途中なら、その文字。作図領域に入力欄（`text_editor.rs`）が開く。
    fn text_entry(&self) -> Option<&text::TextEntry> {
        None
    }

    /// [`Self::text_entry`] を、入力欄が書き換えるための口。
    fn text_entry_mut(&mut self) -> Option<&mut text::TextEntry> {
        None
    }

    /// 打っている文字を捨てて、入力欄を閉じる。ツールが続くなら `true`。
    fn close_entry(&mut self) -> bool {
        false
    }

    /// グリップ編集（Issue #30、ADR-0045）のツールなら自身。既定は `None`。
    ///
    /// `Session` はこれで、グリップ編集だけの扱い（取り消しても選択を残す・空の Enter と `U` で
    /// 取り消す・コマンド名を打ったら取り消して始める・掴んでいるグリップを描く）を決める。
    /// コマンド名で分岐しない（名前を変えたときに黙って壊れる。ADR-0043）。
    fn grip(&self) -> Option<&grip::GripTool> {
        None
    }
}

/// コマンドの実体。
#[derive(Debug)]
pub enum CommandKind {
    /// 対話的なツール。呼ぶたびに新しい状態機械を作る。
    Tool(fn() -> Box<dyn Tool>),
    /// 対話を伴わないコマンド。
    Immediate(Immediate),
}

/// コマンド 1 つぶんの定義。
///
/// `match` 文ではなくこの表にしているのは、**コマンドを列挙できるようにする**ため。
/// コマンドラインの候補表示は先頭一致で全コマンドを走査する必要があり、
/// `match` のままでは名前を取り出せない。
pub struct CommandSpec {
    /// 正式名（`"LINE"`）。
    pub name: &'static str,
    /// エイリアス（`["L"]`）。
    pub aliases: &'static [&'static str],
    /// 候補一覧に出す一行説明。
    pub summary: &'static str,
    /// 実体。
    pub kind: CommandKind,
}

impl std::fmt::Debug for CommandSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // 中身の関数ポインタは出しても意味がないので、名前だけ見せる。
        f.debug_struct("CommandSpec")
            .field("name", &self.name)
            .field("aliases", &self.aliases)
            .finish_non_exhaustive()
    }
}

impl CommandSpec {
    /// 入力がこのコマンドの名前かエイリアスと完全一致するか。`input` は大文字化済みであること。
    fn matches_exactly(&self, input: &str) -> bool {
        self.name == input || self.aliases.contains(&input)
    }

    /// 入力がこのコマンドの名前かエイリアスの先頭に一致するか。`input` は大文字化済みであること。
    fn starts_with(&self, input: &str) -> bool {
        self.name.starts_with(input) || self.aliases.iter().any(|a| a.starts_with(input))
    }

    /// 候補一覧に出すエイリアスの表示（`"L"`、`"RECTANG, REC"`）。
    #[must_use]
    pub fn alias_text(&self) -> String {
        self.aliases.join(", ")
    }

    /// 候補一覧に出す説明。キーボードのショートカットがあれば後ろに添える（`上書き保存  Ctrl+S`）。
    ///
    /// キーは `summary` に書かず、`shortcuts` の表から作る（説明とキーの判定がずれないように）。
    #[must_use]
    pub fn summary_with_key(&self) -> String {
        match shortcuts::command_label(self.name) {
            Some(keys) => format!("{}  {keys}", self.summary),
            None => self.summary.to_owned(),
        }
    }
}

/// 全コマンド。候補一覧にもこの順で出る。
pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        name: "LINE",
        aliases: &["L"],
        summary: "連続線分",
        kind: CommandKind::Tool(|| Box::new(draw::LineTool::default())),
    },
    CommandSpec {
        name: "CIRCLE",
        aliases: &["C"],
        summary: "円（中心+半径 / 直径 / 2点 / 3点 / 接する円）",
        kind: CommandKind::Tool(|| Box::new(circle::CircleTool::default())),
    },
    CommandSpec {
        name: "ARC",
        aliases: &["A"],
        summary: "円弧（3点 / 中心から / 両端から / 続き）",
        kind: CommandKind::Tool(|| Box::new(arc::ArcTool::default())),
    },
    CommandSpec {
        name: "RECTANGLE",
        aliases: &["RECTANG", "REC"],
        summary: "矩形（対角2点 / 中心から / 傾けて・角丸）",
        kind: CommandKind::Tool(|| Box::new(rectangle::RectangleTool::default())),
    },
    CommandSpec {
        name: "POLYLINE",
        aliases: &["PLINE", "PL"],
        summary: "連結ポリライン（線分と円弧）",
        kind: CommandKind::Tool(|| Box::new(draw::PolylineTool::default())),
    },
    CommandSpec {
        name: "POLYGON",
        aliases: &["POL"],
        summary: "正多角形（中心+半径 / 辺から）",
        kind: CommandKind::Tool(|| Box::new(polygon::PolygonTool::default())),
    },
    CommandSpec {
        name: "XLINE",
        aliases: &["XL"],
        summary: "無限長の作図線",
        kind: CommandKind::Tool(|| Box::new(draw::XlineTool::default())),
    },
    CommandSpec {
        name: "TEXT",
        aliases: &["T", "MT", "MTEXT", "DT", "DTEXT"],
        summary: "文字を書く（1 行でも複数行でも）",
        kind: CommandKind::Tool(|| Box::new(text::TextTool::default())),
    },
    CommandSpec {
        name: "TEXTEDIT",
        aliases: &["ED", "DDEDIT"],
        summary: "書いた文字を直す（文字のダブルクリックでも）",
        kind: CommandKind::Tool(|| Box::new(text::TextEditTool::default())),
    },
    CommandSpec {
        name: "DIM",
        aliases: &["D"],
        summary: "寸法（図形か 2 点を指すだけ）",
        kind: CommandKind::Tool(|| Box::new(dimension::DimTool::default())),
    },
    CommandSpec {
        name: "DIMLINEAR",
        aliases: &["DLI"],
        summary: "水平・垂直の寸法",
        kind: CommandKind::Tool(|| Box::new(dimension::DimTool::linear())),
    },
    CommandSpec {
        name: "DIMALIGNED",
        aliases: &["DAL"],
        summary: "斜めの線に平行な寸法",
        kind: CommandKind::Tool(|| Box::new(dimension::DimTool::aligned())),
    },
    CommandSpec {
        name: "DIMRADIUS",
        aliases: &["DRA"],
        summary: "半径の寸法",
        kind: CommandKind::Tool(|| Box::new(dimension::DimTool::radius())),
    },
    CommandSpec {
        name: "DIMDIAMETER",
        aliases: &["DDI"],
        summary: "直径の寸法",
        kind: CommandKind::Tool(|| Box::new(dimension::DimTool::diameter())),
    },
    CommandSpec {
        name: "DIMANGULAR",
        aliases: &["DAN"],
        summary: "角度の寸法",
        kind: CommandKind::Tool(|| Box::new(dimension::DimTool::angular())),
    },
    CommandSpec {
        name: "HATCH",
        aliases: &["H", "BH"],
        summary: "塗る（囲まれた所をクリック。模様は絵で選ぶ）",
        kind: CommandKind::Tool(|| Box::new(hatch::HatchTool::default())),
    },
    CommandSpec {
        name: "ERASE",
        aliases: &["E", "DEL"],
        summary: "選択オブジェクトの削除",
        kind: CommandKind::Tool(|| Box::new(edit::EraseTool)),
    },
    CommandSpec {
        name: "MOVE",
        aliases: &["M"],
        summary: "移動（基点→目的点）",
        kind: CommandKind::Tool(|| Box::new(edit::MoveTool::default())),
    },
    CommandSpec {
        name: "COPY",
        aliases: &["CO", "CP"],
        summary: "複写（複数回継続）",
        kind: CommandKind::Tool(|| Box::new(edit::CopyTool::default())),
    },
    CommandSpec {
        name: "STRETCH",
        aliases: &["S"],
        summary: "交差範囲内の点だけを移動",
        kind: CommandKind::Tool(|| Box::new(edit::StretchTool::default())),
    },
    CommandSpec {
        name: "ROTATE",
        aliases: &["RO"],
        summary: "回転（基点+角度）",
        kind: CommandKind::Tool(|| Box::new(edit::RotateTool::default())),
    },
    CommandSpec {
        name: "SCALE",
        aliases: &["SC"],
        summary: "拡大縮小（基点+尺度）",
        kind: CommandKind::Tool(|| Box::new(edit::ScaleTool::default())),
    },
    CommandSpec {
        name: "MIRROR",
        aliases: &["MI"],
        summary: "鏡像（対称軸の2点）",
        kind: CommandKind::Tool(|| Box::new(edit::MirrorTool::default())),
    },
    CommandSpec {
        name: "TRIM",
        aliases: &["TR"],
        summary: "切り取る（他の全図形が境界）",
        kind: CommandKind::Tool(|| Box::new(edit::CutTool::trim())),
    },
    CommandSpec {
        name: "EXTEND",
        aliases: &["EX"],
        summary: "端を伸ばす（他の全図形が境界）",
        kind: CommandKind::Tool(|| Box::new(edit::CutTool::extend())),
    },
    CommandSpec {
        name: "FILLET",
        aliases: &["F"],
        summary: "角丸め（半径 0 で角をつなぐ）",
        kind: CommandKind::Tool(|| Box::new(edit::CornerTool::fillet())),
    },
    CommandSpec {
        name: "CHAMFER",
        aliases: &["CHA"],
        summary: "面取り（距離 0 で角をつなぐ）",
        kind: CommandKind::Tool(|| Box::new(edit::CornerTool::chamfer())),
    },
    CommandSpec {
        name: "OFFSET",
        aliases: &["O", "OF"],
        summary: "平行な複写（距離・通過点）",
        kind: CommandKind::Tool(|| Box::new(offset::OffsetTool::default())),
    },
    CommandSpec {
        name: "ARRAY",
        aliases: &["AR"],
        summary: "等間隔に並べて複写（縦横・円形）",
        kind: CommandKind::Tool(|| Box::new(array::ArrayTool::default())),
    },
    CommandSpec {
        name: "ALIGN",
        aliases: &["AL"],
        summary: "相手の位置と向きに合わせる（大きさも）",
        kind: CommandKind::Tool(|| Box::new(align::AlignTool::default())),
    },
    CommandSpec {
        name: "MATCHPROP",
        aliases: &["MA"],
        summary: "見た目を別の図形に写す（レイヤ・色）",
        kind: CommandKind::Tool(|| Box::new(match_props::MatchTool::default())),
    },
    CommandSpec {
        name: "JOIN",
        aliases: &["J"],
        summary: "端のつながる線を 1 本にまとめる",
        kind: CommandKind::Tool(|| Box::new(join::JoinTool::default())),
    },
    CommandSpec {
        name: "BREAK",
        aliases: &["BR"],
        summary: "線の 2 点の間を消す・1 点で分ける",
        kind: CommandKind::Tool(|| Box::new(break_at::BreakTool::default())),
    },
    CommandSpec {
        name: "LENGTHEN",
        aliases: &["LEN"],
        summary: "線の端を動かして長さを変える",
        kind: CommandKind::Tool(|| Box::new(lengthen::LengthenTool::default())),
    },
    CommandSpec {
        name: "GROUP",
        aliases: &["G"],
        summary: "選択をグループ化",
        kind: CommandKind::Tool(|| Box::new(edit::GroupTool::default())),
    },
    CommandSpec {
        name: "UNGROUP",
        aliases: &["UNG"],
        summary: "グループを解除",
        kind: CommandKind::Tool(|| Box::new(edit::UngroupTool)),
    },
    CommandSpec {
        name: "EXPLODE",
        aliases: &["X"],
        summary: "ポリライン・コンポーネントを分解",
        kind: CommandKind::Tool(|| Box::new(edit::ExplodeTool)),
    },
    CommandSpec {
        name: "COMPONENT",
        aliases: &["B", "BLOCK"],
        summary: "選択をコンポーネント化（その場で配置に置き換わる）",
        kind: CommandKind::Tool(|| Box::new(component::ComponentTool::default())),
    },
    CommandSpec {
        name: "INSERT",
        aliases: &["I"],
        summary: "コンポーネントを配置",
        kind: CommandKind::Tool(|| Box::new(component::InsertTool::default())),
    },
    CommandSpec {
        name: "REDEFINE",
        aliases: &["RD"],
        summary: "コンポーネント定義の中身を差し替える（全部の配置に反映）",
        kind: CommandKind::Tool(|| Box::new(component::RedefineTool::default())),
    },
    CommandSpec {
        name: "EDITCOMP",
        aliases: &["BE", "BEDIT"],
        summary: "コンポーネントをその場で編集する（ENDCOMP で確定）",
        kind: CommandKind::Tool(|| Box::new(component::EditComponentTool)),
    },
    CommandSpec {
        name: "ENDCOMP",
        aliases: &["BC"],
        summary: "コンポーネントの編集を終えて定義へ書き戻す",
        kind: CommandKind::Immediate(Immediate::EndComponentEdit),
    },
    CommandSpec {
        name: "COMPONENTS",
        aliases: &["CS"],
        summary: "コンポーネントのパネルを開閉（配置・パラメータ）",
        kind: CommandKind::Immediate(Immediate::ComponentPanel),
    },
    CommandSpec {
        name: "PARAM",
        aliases: &["PA"],
        summary: "コンポーネントにパラメータを宣言する",
        kind: CommandKind::Tool(|| Box::new(param::ParamTool::default())),
    },
    CommandSpec {
        name: "BIND",
        aliases: &["BI"],
        summary: "コンポーネントの座標に式を束縛する",
        kind: CommandKind::Tool(|| Box::new(param::BindTool::default())),
    },
    CommandSpec {
        name: "PSET",
        aliases: &["PS"],
        summary: "配置のパラメータを変える（R でリセット）",
        kind: CommandKind::Tool(|| Box::new(param::ParamSetTool::default())),
    },
    CommandSpec {
        name: "DIST",
        aliases: &["DI"],
        summary: "2 点の間を測る（続けて指すと合計も）",
        kind: CommandKind::Tool(|| Box::new(measure::DistTool::default())),
    },
    CommandSpec {
        name: "AREA",
        aliases: &["AA"],
        summary: "面積と周の長さを測る（続けて指すと合計も）",
        kind: CommandKind::Tool(|| Box::new(area::AreaTool::default())),
    },
    CommandSpec {
        name: "ID",
        aliases: &[],
        summary: "点の座標を調べる",
        kind: CommandKind::Tool(|| Box::new(measure::IdTool)),
    },
    CommandSpec {
        name: "LIST",
        aliases: &["LI"],
        summary: "選んだ図形の値を一覧で見る（長さ・面積など）",
        kind: CommandKind::Tool(|| Box::new(list::ListTool)),
    },
    CommandSpec {
        name: "ZOOM",
        aliases: &["Z"],
        summary: "拡大する（窓 / 全体 / 前の表示 / 倍率）",
        kind: CommandKind::Tool(|| Box::new(view::ZoomTool::default())),
    },
    CommandSpec {
        name: "PAN",
        aliases: &["P"],
        summary: "表示を動かす（2 点。中ボタンのドラッグでも）",
        kind: CommandKind::Tool(|| Box::new(view::PanTool::default())),
    },
    CommandSpec {
        name: "UNDO",
        aliases: &["U"],
        summary: "直前の操作を取り消す（コマンドの途中では 1 手戻る）",
        kind: CommandKind::Immediate(Immediate::Undo),
    },
    CommandSpec {
        name: "REDO",
        aliases: &[],
        summary: "取り消した操作をやり直す",
        kind: CommandKind::Immediate(Immediate::Redo),
    },
    CommandSpec {
        name: "LAYER",
        aliases: &["LA"],
        summary: "レイヤパネルの開閉",
        kind: CommandKind::Immediate(Immediate::LayerPanel),
    },
    CommandSpec {
        name: "LAYISO",
        aliases: &[],
        summary: "選んだ図形のレイヤだけ表示（もう一度で戻す）",
        kind: CommandKind::Tool(|| Box::new(layer::IsolateTool::default())),
    },
    CommandSpec {
        name: "LAYOFF",
        aliases: &["LO"],
        summary: "指した図形のレイヤを隠す（続けて何枚でも）",
        kind: CommandKind::Tool(|| Box::new(layer::SwitchTool::hide())),
    },
    CommandSpec {
        name: "LAYON",
        aliases: &[],
        summary: "すべてのレイヤを表示",
        kind: CommandKind::Immediate(Immediate::ShowAllLayers),
    },
    CommandSpec {
        name: "LAYMCUR",
        aliases: &["LMC"],
        summary: "指した図形のレイヤを現在レイヤにする",
        kind: CommandKind::Tool(|| Box::new(layer::MakeCurrentTool)),
    },
    CommandSpec {
        name: "LAYLCK",
        aliases: &[],
        summary: "指した図形のレイヤをロックする",
        kind: CommandKind::Tool(|| Box::new(layer::SwitchTool::lock())),
    },
    CommandSpec {
        name: "LAYULK",
        aliases: &[],
        summary: "指した図形のレイヤのロックを外す",
        kind: CommandKind::Tool(|| Box::new(layer::SwitchTool::unlock())),
    },
    CommandSpec {
        name: "PROPERTIES",
        aliases: &["PR"],
        summary: "プロパティパネルの開閉（選んだ図形の値とレイヤ）",
        kind: CommandKind::Immediate(Immediate::PropertiesPanel),
    },
    CommandSpec {
        name: "SELECTALL",
        aliases: &[],
        summary: "選べる図形をすべて選ぶ（非表示・ロック中のレイヤは除く）",
        kind: CommandKind::Immediate(Immediate::SelectAll),
    },
    CommandSpec {
        name: "SELECTSIMILAR",
        aliases: &["SS"],
        summary: "同じものを選ぶ（種類・レイヤ・色が同じ図形）",
        kind: CommandKind::Tool(|| Box::new(similar::SimilarTool)),
    },
    CommandSpec {
        name: "COPYCLIP",
        aliases: &[],
        summary: "コピー（選んだ図形をクリップボードへ）",
        kind: CommandKind::Immediate(Immediate::CopyClip),
    },
    CommandSpec {
        name: "COPYBASE",
        aliases: &[],
        summary: "基点を指定してコピー",
        kind: CommandKind::Tool(|| Box::new(paste::CopyBaseTool)),
    },
    CommandSpec {
        name: "CUTCLIP",
        aliases: &[],
        summary: "切り取り（コピーして消す）",
        kind: CommandKind::Immediate(Immediate::CutClip),
    },
    CommandSpec {
        name: "PASTECLIP",
        aliases: &[],
        summary: "貼り付け（位置を指定）",
        kind: CommandKind::Immediate(Immediate::PasteClip),
    },
    CommandSpec {
        name: "PASTEORIG",
        aliases: &[],
        summary: "元の座標に貼り付け",
        kind: CommandKind::Immediate(Immediate::PasteOriginal),
    },
    CommandSpec {
        name: "NEW",
        aliases: &[],
        summary: "新規図面",
        kind: CommandKind::Immediate(Immediate::File(FileAction::New)),
    },
    CommandSpec {
        name: "OPEN",
        aliases: &[],
        summary: "図面を開く（.ymc / .dxf）",
        kind: CommandKind::Immediate(Immediate::File(FileAction::Open)),
    },
    CommandSpec {
        name: "SAVE",
        aliases: &["QSAVE"],
        summary: "上書き保存",
        kind: CommandKind::Immediate(Immediate::File(FileAction::Save)),
    },
    CommandSpec {
        name: "SAVEAS",
        aliases: &[],
        summary: "名前を付けて保存",
        kind: CommandKind::Immediate(Immediate::File(FileAction::SaveAs)),
    },
    CommandSpec {
        name: "PRINT",
        aliases: &["PLOT"],
        summary: "印刷・PDF に保存",
        kind: CommandKind::Immediate(Immediate::File(FileAction::Print)),
    },
    CommandSpec {
        name: "EXPORT",
        aliases: &["EXP"],
        summary: "SVG・PNG・PDF に書き出す",
        kind: CommandKind::Immediate(Immediate::File(FileAction::Export)),
    },
    CommandSpec {
        name: "HELP",
        aliases: &["?"],
        summary: "コマンドとキーの一覧",
        kind: CommandKind::Immediate(Immediate::Help),
    },
    CommandSpec {
        name: "QUIT",
        aliases: &["EXIT"],
        summary: "終了",
        kind: CommandKind::Immediate(Immediate::File(FileAction::Quit)),
    },
];

/// 候補一覧に出す最大件数。
pub const MAX_SUGGESTIONS: usize = 8;

/// 名前またはエイリアスの完全一致でコマンドを引く。大文字小文字は区別しない。
#[must_use]
pub fn lookup(input: &str) -> Option<&'static CommandSpec> {
    let upper = input.trim().to_uppercase();
    if upper.is_empty() {
        return None;
    }
    COMMANDS.iter().find(|c| c.matches_exactly(&upper))
}

/// 先頭一致する候補を返す。名前とエイリアスの両方を見る。
///
/// 並び順は「エイリアス完全一致 → 名前の先頭一致 → エイリアスのみの先頭一致」。
/// `L` と打ったとき `LINE`（エイリアス完全一致）が先頭に来てほしいため。
#[must_use]
pub fn suggestions(prefix: &str) -> Vec<&'static CommandSpec> {
    let upper = prefix.trim().to_uppercase();
    if upper.is_empty() {
        return Vec::new();
    }

    let mut hits: Vec<&'static CommandSpec> =
        COMMANDS.iter().filter(|c| c.starts_with(&upper)).collect();

    // 安定ソートなので、同じ順位のものは COMMANDS の並び順が保たれる。
    hits.sort_by_key(|c| {
        if c.aliases.contains(&upper.as_str()) {
            0
        } else if c.name.starts_with(&upper) {
            1
        } else {
            2
        }
    });
    hits.truncate(MAX_SUGGESTIONS);
    hits
}

/// コマンド名またはエイリアスからツールを作る。
///
/// 大文字小文字は区別しない。
#[must_use]
pub fn create(input: &str) -> Option<Box<dyn Tool>> {
    match lookup(input)?.kind {
        CommandKind::Tool(make) => Some(make()),
        CommandKind::Immediate(_) => None,
    }
}

/// 即座に実行できるコマンドか調べる。
///
/// UNDO / REDO などは対話が無いのでツールにしない。
#[must_use]
pub fn immediate(input: &str) -> Option<Immediate> {
    match lookup(input)?.kind {
        CommandKind::Immediate(cmd) => Some(cmd),
        CommandKind::Tool(_) => None,
    }
}

/// 対話を伴わないコマンド。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Immediate {
    /// 直前の操作を取り消す。
    Undo,
    /// 取り消した操作をやり直す。
    Redo,
    /// レイヤパネルの開閉。
    LayerPanel,
    /// すべてのレイヤを表示する。
    ShowAllLayers,
    /// コンポーネントパネルの開閉。
    ComponentPanel,
    /// プロパティパネルの開閉。
    PropertiesPanel,
    /// コマンドとキーの一覧を開く。
    Help,
    /// 選べる図形をすべて選ぶ（`Session::select_all`。Ctrl+A と同じ）。
    SelectAll,
    /// 選んだ図形をコピーする（Ctrl+C と同じ）。
    CopyClip,
    /// 選んだ図形を切り取る（Ctrl+X と同じ）。
    CutClip,
    /// クリップボードの図形を、位置を聞いて貼る（Ctrl+V と同じ）。
    PasteClip,
    /// クリップボードの図形を、元の座標に貼る。
    PasteOriginal,
    /// コンポーネントの編集を終える。
    EndComponentEdit,
    /// ファイル操作。
    File(FileAction),
}

impl Immediate {
    /// 履歴表示に使う名前。
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Undo => "UNDO",
            Self::Redo => "REDO",
            Self::LayerPanel => "LAYER",
            Self::ShowAllLayers => "LAYON",
            Self::ComponentPanel => "COMPONENTS",
            Self::PropertiesPanel => "PROPERTIES",
            Self::Help => "HELP",
            Self::SelectAll => "SELECTALL",
            Self::CopyClip => "COPYCLIP",
            Self::CutClip => "CUTCLIP",
            Self::PasteClip => "PASTECLIP",
            Self::PasteOriginal => "PASTEORIG",
            Self::EndComponentEdit => "ENDCOMP",
            Self::File(a) => a.command_name(),
        }
    }

    /// UI のボタンから押されたとき、**実行中のコマンドを中断せずに**動かすか。
    ///
    /// 真になるのは、図面の図形にも実行中のツールの状態にも触れないもの。
    /// POLYLINE を打っている途中でレイヤパネルを開いても、確定前の図形が消えないように
    /// （AutoCAD の透過コマンドに当たる。ADR-0037 決定 3）。
    ///
    /// - パネルを開閉するだけのもの（LAYER / COMPONENTS / PROPERTIES）と、一覧の窓（HELP）
    /// - 印刷と書き出し（PRINT / EXPORT）。図形を変えない。窓を閉じれば、続きを描ける
    /// - 保存（SAVE / SAVEAS）。図形を変えず、`Ctrl+S` は元から実行中のツールに触れない。
    ///   ボタンだけが中断して選択も外していた（PR #42 の操作レビュー）。確定前の図形
    ///   （打っている途中のポリラインなど）は図面に入っていないので、保存されないのは `Ctrl+S` と同じ
    ///
    /// UNDO / REDO は、実行中は**そのコマンドの手**に対する操作になる（UNDO は 1 手戻る、REDO は
    /// 「途中ではやり直せない」と案内するだけ。`Session::run_immediate`、ADR-0052）。中断してから
    /// 図面を取り消すと、ボタンに書いてある `Ctrl+Z` や打った `U` と違う結果になる。
    ///
    /// LAYON は、レイヤパネルのチェックと同じで、実行中のツールに触れない。
    ///
    /// COPYCLIP は選択を写すだけで、図面も実行中のツールも変えない。
    ///
    /// ENDCOMP は編集を終え、NEW / OPEN / 終了は図面を入れ替える（捨てる）ので中断する。
    /// SELECTALL は選択を変える（実行中のツールが前提にしている選択を
    /// 横から変えない）ので中断する。ただし選択待ちの間だけは中断せずに選び足す
    /// （`Session::start_command_from_ui`。Ctrl+A と同じ。ADR-0044）。
    /// `_` を書かずに全部の種類を並べて、種類を足したときにここで決めさせる。
    #[must_use]
    pub fn keeps_running_command(self) -> bool {
        match self {
            Self::LayerPanel
            | Self::ShowAllLayers
            | Self::ComponentPanel
            | Self::PropertiesPanel
            | Self::Help
            | Self::Undo
            | Self::Redo
            | Self::CopyClip
            | Self::File(
                FileAction::Save | FileAction::SaveAs | FileAction::Print | FileAction::Export,
            ) => true,
            Self::SelectAll
            | Self::CutClip
            | Self::PasteClip
            | Self::PasteOriginal
            | Self::EndComponentEdit
            | Self::File(FileAction::New | FileAction::Open | FileAction::Quit) => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aliases_resolve_to_expected_tools() {
        for (alias, expected) in [
            ("L", "LINE"),
            ("line", "LINE"),
            ("C", "CIRCLE"),
            ("A", "ARC"),
            ("REC", "RECTANGLE"),
            ("PL", "POLYLINE"),
            ("E", "ERASE"),
            ("M", "MOVE"),
            ("CO", "COPY"),
            ("Z", "ZOOM"),
        ] {
            let tool = create(alias).unwrap_or_else(|| panic!("{alias} が解決できない"));
            assert_eq!(tool.name(), expected, "エイリアス {alias}");
        }
    }

    /// 指示書のコマンド表にある正式名がすべて起動できること。
    #[test]
    fn canonical_names_resolve() {
        for name in [
            "LINE",
            "CIRCLE",
            "ARC",
            "RECTANGLE",
            "POLYLINE",
            "ERASE",
            "MOVE",
            "COPY",
        ] {
            assert!(create(name).is_some(), "{name} が起動できない");
        }
    }

    #[test]
    fn case_is_ignored() {
        assert!(create("  line  ").is_some());
        assert!(create("LiNe").is_some());
    }

    #[test]
    fn unknown_command_is_rejected() {
        assert!(create("NOPE").is_none());
        assert!(create("").is_none());
    }

    #[test]
    fn undo_and_redo_are_immediate() {
        assert_eq!(immediate("U"), Some(Immediate::Undo));
        assert_eq!(immediate("undo"), Some(Immediate::Undo));
        assert_eq!(immediate("REDO"), Some(Immediate::Redo));
        assert_eq!(immediate("LA"), Some(Immediate::LayerPanel));
        assert_eq!(immediate("save"), Some(Immediate::File(FileAction::Save)));
        assert_eq!(immediate("OPEN"), Some(Immediate::File(FileAction::Open)));
        assert_eq!(immediate("LINE"), None);
    }

    /// UNDO は即時コマンド、ツールとしては存在しないこと。
    #[test]
    fn undo_is_not_a_tool() {
        assert!(create("UNDO").is_none());
        assert!(create("REDO").is_none());
    }

    #[test]
    fn editing_tools_want_selection() {
        for name in ["ERASE", "MOVE", "COPY"] {
            assert!(
                create(name).unwrap().wants_selection(),
                "{name} は選択を必要とするはず"
            );
        }
        for name in ["LINE", "CIRCLE", "ARC"] {
            assert!(
                !create(name).unwrap().wants_selection(),
                "{name} は選択を必要としないはず"
            );
        }
    }

    /// 表のデータ化で候補が引けるようになったこと。
    #[test]
    fn suggestions_match_prefix_of_name() {
        let names: Vec<_> = suggestions("LIN").iter().map(|c| c.name).collect();
        assert_eq!(names, vec!["LINE"]);

        let names: Vec<_> = suggestions("RE").iter().map(|c| c.name).collect();
        assert!(names.contains(&"RECTANGLE"));
        assert!(names.contains(&"REDO"));
    }

    /// エイリアスにも先頭一致すること。
    #[test]
    fn suggestions_match_prefix_of_alias() {
        // "PL" は POLYLINE のエイリアス完全一致。PRINT のエイリアス PLOT の先頭でもある。
        let names: Vec<_> = suggestions("PL").iter().map(|c| c.name).collect();
        assert_eq!(names, vec!["POLYLINE", "PRINT"]);
    }

    /// エイリアス完全一致が先頭に来ること。"C" は CIRCLE のエイリアスであり、
    /// COPY の名前の先頭でもあるので、CIRCLE が先に来てほしい。
    #[test]
    fn exact_alias_match_is_ranked_first() {
        let names: Vec<_> = suggestions("C").iter().map(|c| c.name).collect();
        assert_eq!(names.first(), Some(&"CIRCLE"), "実際の順: {names:?}");
        assert!(names.contains(&"COPY"), "COPY も候補に出るはず: {names:?}");
    }

    #[test]
    fn suggestions_ignore_case_and_whitespace() {
        let lower: Vec<_> = suggestions("lin").iter().map(|c| c.name).collect();
        let padded: Vec<_> = suggestions("  LIN  ").iter().map(|c| c.name).collect();
        assert_eq!(lower, vec!["LINE"]);
        assert_eq!(padded, vec!["LINE"]);
    }

    #[test]
    fn empty_prefix_yields_no_suggestions() {
        assert!(suggestions("").is_empty());
        assert!(suggestions("   ").is_empty());
    }

    #[test]
    fn unknown_prefix_yields_no_suggestions() {
        assert!(suggestions("XYZZY").is_empty());
    }

    /// 候補は上限で打ち切られること。
    #[test]
    fn suggestions_are_capped() {
        // 全コマンドに先頭一致する接頭辞は無いので、上限そのものを検査する。
        let all = suggestions("S");
        assert!(all.len() <= MAX_SUGGESTIONS);
        assert!(
            COMMANDS.len() > MAX_SUGGESTIONS,
            "上限の検査に意味がある前提"
        );
    }

    /// 表のどのコマンドも、自分の名前で引ける。
    #[test]
    fn every_command_resolves_by_its_own_name() {
        for spec in COMMANDS {
            let found = lookup(spec.name).unwrap_or_else(|| panic!("{} が引けない", spec.name));
            assert_eq!(found.name, spec.name);
            for alias in spec.aliases {
                let found = lookup(alias).unwrap_or_else(|| panic!("{alias} が引けない"));
                assert_eq!(found.name, spec.name, "エイリアス {alias}");
            }
        }
    }

    /// 名前とエイリアスが表全体で重複していないこと。
    /// 重複すると先に書いた方が勝ち、後のコマンドが起動できなくなる。
    #[test]
    fn command_names_and_aliases_are_unique() {
        let mut seen = std::collections::BTreeSet::new();
        for spec in COMMANDS {
            assert!(seen.insert(spec.name), "名前が重複: {}", spec.name);
            for alias in spec.aliases {
                assert!(seen.insert(alias), "エイリアスが重複: {alias}");
            }
        }
    }

    /// すべてのコマンドに説明文があること（候補一覧に出るため）。
    #[test]
    fn every_command_has_a_summary() {
        for spec in COMMANDS {
            assert!(!spec.summary.is_empty(), "{} に説明が無い", spec.name);
        }
    }

    #[test]
    fn stretch_is_registered_with_alias_s() {
        let spec = lookup("S").expect("S が引けない");
        assert_eq!(spec.name, "STRETCH");
        assert_eq!(create("STRETCH").unwrap().name(), "STRETCH");
        assert!(create("S").unwrap().wants_selection());
    }
}
