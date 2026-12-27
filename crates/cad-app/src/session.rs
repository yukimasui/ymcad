//! コマンドライン・ツール・選択をつなぐ層。
//!
//! ここが「ユーザーの操作 → [`Command`](cad_core::Command) の適用」の唯一の流れになる。
//! 図面を変更するのは `Document::apply` / `undo` / `redo` だけで、
//! ラバーバンドなどの途中状態は一切 `Document` に入れない。

use std::collections::BTreeSet;
use std::rc::Rc;

use cad_core::command::{dimensions_after, Picked};
use cad_core::component;
use cad_core::dimension::TextPlace;
use cad_core::geom::tolerance::len_tolerance;
use cad_core::geom::{Aabb, Gap, Line, Point2, Vec2};
use cad_core::snap::{SnapBase, SnapKind};
use cad_core::{Document, Entity, EntityId, Geometry, GroupId, LayerId};

use crate::cmdline::coord::CoordInput;
use crate::cmdline::dimension::{self, DimKind, Field};
use crate::cmdline::keys::DrawingKey;
use crate::cmdline::options;
use crate::cmdline::{answer_line, calc, coord, CommandLine, LineKind, Submission};
use crate::command_label::display_name;
use crate::editing::{self, EditHistory, EditSession, Unfinished, EXIT_COMMAND};
use crate::enclosed::{Enclosed, Tinted};
use crate::grips::shown::ShownGrips;
use crate::grips::{self, Grip, GripGroup};
use crate::hatch_patterns::HatchSettings;
use crate::input::ViewAction;
use crate::properties::{self, MOVE_TO_LAYER_COMMAND};
use crate::selection::{self, Picker, Selection, WindowMode};
use crate::tools::break_at::BreakCache;
use crate::tools::dimension::FrameCache;
use crate::tools::draw::{check_range, TOO_LARGE};
use crate::tools::edit::EraseTool;
use crate::tools::entity_preview::Boundaries;
use crate::tools::grip::GripTool;
use crate::tools::offset::OffsetCache;
use crate::tools::paste::CopyBaseTool;
use crate::tools::text::TextEntry;
use crate::tools::{
    self, EntityPreview, Immediate, LockedShapes, PreviewCtx, StepInput, StepOutcome, Tool,
    ToolCtx, ToolSettings,
};
use crate::unseen;

/// UI に対する要求。図面の変更ではないのでコマンドにはしない。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiAction {
    /// レイヤパネルの開閉。
    ToggleLayerPanel,
    /// コンポーネントパネルの開閉。
    ToggleComponentPanel,
    /// プロパティパネルの開閉。
    TogglePropertiesPanel,
    /// コマンドとキーの一覧を開く。
    OpenHelp,
    /// ファイル操作。
    File(crate::file_ops::FileAction),
}

/// キャンバスのクリックが何を意味するかの段階。
///
/// [`Session::click_target`] の分岐そのもの。ホバーの結果を使い回すかの判断
/// （`hover::Hover`）にも使う。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickStage {
    /// 待機中、または選択待ち（「オブジェクトを選択」）。拾った図形を選択に足す・外す。
    Select(LockedShapes),
    /// 図形を指す段階（TRIM / EXTEND / FILLET / CHAMFER など。`Tool::wants_entity`）。
    Entity(LockedShapes),
    /// 点や値の入力待ち。クリックは点としてツールへ渡る。
    Point,
}

/// 打たれた文字を式として扱った結果（[`Session::settle_sum`]）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sum {
    /// 式ではない。ここでは計算しない。
    NotOne,
    /// 計算して、答えを履歴に残した。
    Told,
    /// 計算できないので断り、文字を入力欄へ戻した。
    Refused,
}

/// キャンバスをクリックしたら何が起きるか（[`Session::click_target`]）。
///
/// クリック（[`Session::handle_click`]）もホバーの強調もこれを通すので、
/// **強調される図形とクリックで拾われる図形は構造上一致する**（ADR-0042）。
#[derive(Clone, Debug, PartialEq)]
pub enum ClickTarget {
    /// 点として実行中のツールへ渡る（点の入力待ち、または図形を指す段階で何も拾えなかった）。
    Point(Point2),
    /// 図形を指す段階で拾えた図形。グループには広げない（指したのはその 1 つ）。
    Entity {
        /// 拾った図形。
        id: EntityId,
        /// クリック位置（TRIM はどちら側を切るか、FILLET はどちら側を残すかに使う）。
        at: Point2,
    },
    /// 待機中・選択待ちで拾えた図形。グループの一員なら、編集できる一員すべて（Issue #51 案 A）。
    Select(Vec<EntityId>),
    /// 待機中・選択待ちで何も拾えなかった。
    Nothing,
    /// 待機中に、選択した図形のグリップに当たった（Issue #30）。クリックすると掴む。
    ///
    /// 同じ位置に重なったグリップ（選んだ図形どうしの共有点）は束でまとめて掴む（段階 2）。
    /// 図形のピックより優先する。強調（紫の縁取り）は出さない。クリックの結果は「選ぶ」ではなく
    /// 「掴む」なので（ADR-0042「強調 = クリックの結果」）、乗せたグリップを大きく描いて示す。
    Grip(GripGroup),
}

impl ClickTarget {
    /// ホバーで強調する図形。点として渡る・何も拾えないときは空。
    #[must_use]
    pub fn highlighted(&self) -> &[EntityId] {
        match self {
            Self::Entity { id, .. } => std::slice::from_ref(id),
            Self::Select(ids) => ids,
            Self::Point(_) | Self::Nothing | Self::Grip(_) => &[],
        }
    }
}

/// 選択から外れた理由の案内（[`Session::drop_note`]）。
#[derive(Debug)]
struct DropNote {
    /// 案内を出した時点の図面の版番号。
    doc_revision: u64,
    /// 案内を出した時点の選択の版番号。
    selection_revision: u64,
    text: String,
}

/// 実行中コマンドが無いときのプロンプト。
const IDLE_PROMPT: &str = "コマンド:";
/// 選択待ちのプロンプト。
const SELECT_PROMPT: &str = "オブジェクトを選択 [前回の選択(P)/最後の図形(L)] (Enter で確定):";

/// 全選択が効かない段階（点や値の入力中・図形を指す段階）で Ctrl+A を押したときの案内（Issue #74 の 1）。
///
/// キーは消費される（入力欄の文字の全選択にもならない）ので、何も出さないと「効かなかった」のか
/// 「押し損ねた」のか分からない。効く段階をプロンプトの言葉で示す。エラー（赤）ではなく案内（灰色）。
pub(crate) const SELECT_ALL_UNAVAILABLE: &str =
    "全選択: 「コマンド:」か「オブジェクトを選択」のときに使えます";

/// 選択待ちで `SELECTALL` と同じに扱う語（AutoCAD の「オブジェクトを選択: ALL」。Issue #74 の 2）。
///
/// 選択待ちの間だけ。選択待ちではコマンド名を受け付けないので ARC の別名 `A` などとは衝突せず、
/// ZOOM の `ALL` は ZOOM の実行中（点や値を待つ段階）にしか届かないので、これとも衝突しない。
const SELECT_ALL_WORD: &str = "ALL";

/// グリップを出す選択数の上限（Issue #30 ユーザー判断 4）。超えたら出さず、ステータスバーで知らせる。
/// 丸ごと選んだグループは、出る四角が 1 つなので 1 個と数える（[`ShownGrips::count`]）。
///
/// グリップの一覧は毎フレーム選択から作るので、全選択（1 万図形）でもフレーム時間が延びないように
/// 上限で打ち切る。AutoCAD の `GRIPOBJLIMIT` の既定と同じ 100。
pub const MAX_GRIP_SELECTION: usize = 100;

/// コンポーネントの編集に入ったときの案内。
const EDITING_NOTE: &str = "コンポーネントを編集中です（ENDCOMP で確定）";
/// コンポーネントの編集を終えたときの案内。
const EDIT_ENDED: &str = "コンポーネントの編集を終えました";
const EDIT_ENDED_UNTOUCHED: &str = "コンポーネントの編集を終えました（変更はありません）";

mod aim;
mod clipboard;
pub(crate) mod dimension_notes;
mod follow_limit;
pub mod layers;
mod recall;
pub mod shape_menu;
mod steps;
mod two_clicks;
mod typing;
mod zoom_midway;

pub use aim::AimChoice;
pub use clipboard::Place;
pub(crate) use two_clicks::CORNER_PROMPT;

/// コマンドラインとツールの実行状態。
pub struct Session {
    /// コマンドライン。
    pub cmdline: CommandLine,
    /// 現在の選択。
    pub selection: Selection,
    /// 前回の選択（`P`）。コマンドで使ったか、利用者が外したもの。
    previous: Selection,
    /// 実行中のツール。
    tool: Option<Box<dyn Tool>>,
    /// ツール開始前の選択待ち段階か。
    awaiting_selection: bool,
    /// 実行中のコマンドの 1 手ごとの控え（古い順）。「1 手戻る」で新しいものから戻す（ADR-0052）。
    /// コマンドが終わったら空にする（[`Self::end_tool`]）。待機中は必ず空。
    steps: Vec<steps::Step>,
    /// コンポーネントの編集セッション。編集中だけ `Some`。
    editing: Option<EditSession>,
    /// 編集に入った・出たの記録。出入りを取り消したときに `editing` も戻す。
    edit_history: EditHistory,
    /// レイヤを絞る前の表示。絞っている間だけ `Some`。
    isolation: Option<layers::Isolation>,
    /// 絞った・戻した記録。取り消したときに `isolation` も戻す。
    isolations: EditHistory<layers::View>,
    /// 手で全部を表示して終わった絞り。
    ended: Vec<layers::Ended>,
    /// 右クリックのメニューを、ロックした図形の上で開いたときの、そのレイヤ。
    menu_layer: Option<LayerId>,
    /// 右クリックのメニューを、選んである図形の上でない所で開いたか。
    menu_away: bool,
    /// 右クリックのメニューを開いたとき指していたポリライン。
    menu_path: Option<shape_menu::PointedPath>,
    /// 直前にコマンドを適用したとき、値が大きすぎて断られたか。
    is_too_large: bool,
    /// これから付ける寸法の、文字の位置（[`Self::follow_drawing`]）。
    dim_text_place: TextPlace,
    /// 選択に使われた交差窓の矩形（モデル座標）。
    ///
    /// STRETCH が「どの点を動かすか」を決めるのに使う。窓選択やクリックでは増えない。
    /// AutoCAD は交差窓を複数回重ねられるので蓄積する。
    crossing_rects: Vec<Aabb>,
    /// 選択のうち、交差窓で選んだ図形。残りはクリックや窓選択で選んだもので、STRETCH が丸ごと動かす。
    ///
    /// 窓との重なりから後で求めると、グループの相方として一緒に選ばれたものや、伸ばした後にもう一度
    /// 伸ばすものを、個別に選んだものと取り違える。
    crossed: Selection,
    /// 2 回のクリックの囲みの、1 つ目の角。
    window_start: Option<two_clicks::WindowStart>,
    /// このフレームで発生したビュー操作。
    view_actions: Vec<ViewAction>,
    /// このフレームで発生した UI 要求。
    ui_actions: Vec<UiAction>,
    /// コマンド間で覚える設定（FILLET の半径など）。
    settings: ToolSettings,
    /// キャンバス上のカーソル位置（モデル座標、スナップ・直交・極トラッキングの後、寸法の固定をかける前）。
    ///
    /// 直接距離入力と寸法入力の `Enter` で、向きや欠けた値をカーソルから決めるのに使う。
    /// カーソルが作図領域の外にあるときは `None`。
    cursor: Option<Point2>,
    /// 描いた円弧と、その描き始めの点（[`Tool::drawn_from`]）。取り消した円弧のものも残る（やり直すと
    /// 同じ ID で戻る）。
    drawn_from: Vec<(EntityId, Point2)>,
    /// 選択肢の `Enter` をボタンで押してから、マウスが動いていないか（[`Self::is_resting`]）。
    is_resting: bool,
    /// リボンのメニューで選んだ始め方の、打つ字。図形を選ぶ段階があれば、選び終えてから効かせる。
    way: Option<String>,
    /// 画面下の `Enter` のボタンで送った文字。断られたら入力欄へ戻す。
    pressed_text: Option<String>,
    /// カーソルが吸い付いている点の種類。
    snapped: Option<SnapKind>,
    /// 吸い付く前のカーソル位置（[`Self::set_unsnapped`]）。
    unsnapped: Option<Point2>,
    /// グリッドに合わせる前のカーソル（[`Self::set_toward`]）。
    toward: Option<Point2>,
    /// 指している点が、グリッドに吸い付いた点か（[`Self::set_on_grid`]）。
    is_on_grid: bool,
    /// クリックしたら指すことになる図形と、その位置。
    pointed: Option<(EntityId, Point2)>,
    /// 画面の 1px に当たる図面の長さ。文字の最初の高さを、いまの表示から決めるのに使う。
    px_len: f64,
    /// 文字の入力欄を開いた回数（[`Self::entries_opened`]）。
    entries_opened: u64,
    /// この図面で、自動で決めて使った文字の高さ。拡大や縮小で、次の文字の大きさが変わらないように。
    auto_text_height: Option<f64>,
    /// `Esc` で捨てた文字までの手。コマンドが終わった直後の `Ctrl+Z` で戻す（`steps.rs`）。
    discarded: Vec<steps::Step>,
    /// 文字の入力欄の中で効かせる、ボタンの元に戻す・やり直す。
    undo_in_field: Option<Immediate>,
    /// 選択から外れた理由の案内と、そのときの図面と選択の版番号。
    ///
    /// コマンドラインは画面の下で、操作した人が見ているのは右のパネルなので、パネルにも出す。
    /// どちらかの版番号が変わったら（選び直した、Undo で戻した、ほかの変更をした）古い案内に
    /// なるので、[`Self::drop_note`] は返さない。移した直後は選択が空なので、選択の版だけでは
    /// 空のまま進む操作（Undo など）で消えない。
    drop_note: Option<DropNote>,
    /// 画面に出すグリップの一覧（図面・選択・縮尺が変わるまで使い回す）。
    shown_grips: ShownGrips,
    /// これから置くものは置いても見えない、と前もって言った文（[`Self::foretell_unseen`]）。
    foretold: Option<String>,
    /// OFFSET の、最後に求めた形。
    offsets: OffsetCache,
    /// BREAK で最後に求めた形。
    breaks: BreakCache,
    /// 部品を枠だけで見せる境目の控え（寸法のツールが使う）。
    frames: FrameCache,
    /// カーソルの所の、囲まれた所。
    enclosed: Enclosed,
    /// HATCH で次に塗る模様。
    hatch: HatchSettings,
    /// `Shift` を押しているか（[`Self::set_shift`]）。
    shift: bool,
    /// 次の 1 点の決め方（1 回だけのスナップ・2 点の中点）。
    aim: aim::Aim,
    /// 最後に決めた点。コマンドが終わっても覚えておき、次のコマンドの 1 点目の `@` をここから測る。
    latest_point: Option<Point2>,
    /// `'Z` を挟んでいる間、脇へ置いたコマンド。
    paused: Option<zoom_midway::Paused>,
    /// クリップボードへ渡す分。
    exchange: clipboard::Exchange,
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

impl Session {
    /// 初期状態。
    #[must_use]
    pub fn new() -> Self {
        let mut cmdline = CommandLine::new();
        cmdline.info("ymcad — コマンド名またはエイリアスを入力してください (例: L, C, REC)");
        // 図面を開いたときの札に、起動の案内を混ぜない。
        cmdline.notices_read();
        Self {
            cmdline,
            selection: Selection::new(),
            previous: Selection::new(),
            tool: None,
            awaiting_selection: false,
            steps: Vec::new(),
            editing: None,
            edit_history: EditHistory::default(),
            isolation: None,
            isolations: EditHistory::default(),
            ended: Vec::new(),
            menu_layer: None,
            menu_away: false,
            menu_path: None,
            is_too_large: false,
            dim_text_place: TextPlace::default(),
            crossing_rects: Vec::new(),
            crossed: Selection::new(),
            window_start: None,
            view_actions: Vec::new(),
            ui_actions: Vec::new(),
            settings: ToolSettings::default(),
            cursor: None,
            px_len: 1.0,
            entries_opened: 0,
            auto_text_height: None,
            discarded: Vec::new(),
            undo_in_field: None,
            aim: aim::Aim::default(),
            latest_point: None,
            paused: None,
            drop_note: None,
            shown_grips: ShownGrips::default(),
            foretold: None,
            drawn_from: Vec::new(),
            pressed_text: None,
            is_resting: false,
            way: None,
            snapped: None,
            unsnapped: None,
            toward: None,
            is_on_grid: false,
            pointed: None,
            offsets: OffsetCache::default(),
            breaks: BreakCache::default(),
            frames: FrameCache::default(),
            enclosed: Enclosed::default(),
            hatch: HatchSettings::default(),
            shift: false,
            exchange: clipboard::Exchange::default(),
        }
    }

    /// コマンド間で覚える設定（FILLET の半径など）。起動をまたいで覚えるために読み書きする。
    #[must_use]
    pub fn tool_settings(&self) -> ToolSettings {
        self.settings
    }

    /// 前の起動で覚えた設定を入れる。
    pub fn set_tool_settings(&mut self, settings: ToolSettings) {
        self.settings = settings;
    }

    /// 図形をロック・非表示のレイヤへ移して選択から外れたときの案内。次に図面か選択が変わるまで返す。
    ///
    /// プロパティパネルとレイヤパネルが、選択が空の表示の上に出す。
    #[must_use]
    pub fn drop_note(&self, doc: &Document) -> Option<&str> {
        self.drop_note
            .as_ref()
            .filter(|n| {
                n.doc_revision == doc.revision()
                    && n.selection_revision == self.selection.revision()
            })
            .map(|n| n.text.as_str())
    }

    /// いま表示すべきプロンプト。
    #[must_use]
    pub fn prompt(&self) -> String {
        if self.window_start().is_some() {
            return two_clicks::CORNER_PROMPT.to_owned();
        }
        if self.awaiting_selection {
            let own = self.tool.as_ref().and_then(|t| t.selection_prompt());
            return own.unwrap_or_else(|| SELECT_PROMPT.to_owned());
        }
        if let Some(prompt) = self.aim.prompt() {
            return prompt.to_owned();
        }
        match &self.tool {
            Some(t) => {
                let shifted = self.shift.then(|| t.prompt_while_shift()).flatten();
                shifted.unwrap_or_else(|| t.prompt_with(&self.shown_settings()))
            }
            None => IDLE_PROMPT.to_owned(),
        }
    }

    /// ヒントの「今できること」（Issue #27 段階 2）に渡す、いまの段階。何も実行しておらず、囲みの途中でも
    /// なければ `None`。
    #[must_use]
    pub fn hint_stage(&self) -> Option<crate::cmdline::actions::Stage> {
        if self.tool.is_none() && self.window_start().is_none() {
            return None;
        }
        Some(crate::cmdline::actions::Stage {
            selecting: self.awaiting_selection,
            gripping: self.is_gripping(),
            wants_entity: !self.awaiting_selection && self.wants_entity(),
            pointer_hints: self
                .tool
                .as_ref()
                .map_or(&[], |t| t.pointer_hints(self.shift)),
            option_hints: self.tool.as_ref().map_or(&[], |t| t.option_hints()),
            takes_side: self.takes_side(),
            has_base: !self.awaiting_selection && self.last_point().is_some(),
            borrows_base: !self.awaiting_selection && self.borrowed_base().is_some(),
            click_confirms: self.click_confirms_typed(),
            settles_typed: self.settles_typed(),
            escape_clears: self.escape_clears_typed(),
            escape_restores: false,
            words_become_text: self.tool.as_ref().is_some_and(|t| t.keeps_words_as_typed()),
            can_step_back: self.can_step_back() || self.aim.is_between(),
            esc: self.aim_escape(),
        })
    }

    /// 実行中のツールがあるか。
    #[must_use]
    pub fn has_active_tool(&self) -> bool {
        self.tool.is_some()
    }

    /// 点の入力を待っている状態か。キャンバスのクリックを点として扱うかの判断に使う。
    #[must_use]
    pub fn wants_point(&self) -> bool {
        self.tool.is_some() && !self.awaiting_selection
    }

    /// 実行中のツールがクリックを「図形の指定」として受け取りたいか。
    #[must_use]
    pub fn wants_entity(&self) -> bool {
        self.tool.as_ref().is_some_and(|t| t.wants_entity())
    }

    /// カーソルを図形の点へ吸い付けるか。次の 1 点の決め方（[`aim`]）を選べるのも、この間だけ。
    ///
    /// 名前・式・数値を打つ段階では偽。印を出すと、クリックで決まるように見える。
    /// クリックで側だけを決める段階（[`Self::takes_side`]）と、見る範囲を決める段階
    /// （[`Tool::frames_view`]）、囲まれた所を指す段階（[`Self::aims_at_region`]）でも偽。
    #[must_use]
    pub fn wants_snap(&self) -> bool {
        let frames_view = self.tool.as_ref().is_some_and(|t| t.frames_view());
        self.takes_point() && !self.takes_side() && !frames_view && !self.aims_at_region()
    }

    /// 囲まれた所を指す段階か（[`Tool::region_asked`]）。
    pub fn aims_at_region(&self) -> bool {
        self.takes_point()
            && self
                .tool
                .as_ref()
                .is_some_and(|t| t.region_asked().is_some())
    }

    /// クリックを、点の位置ではなく側だけに使うか（[`Tool::takes_side`]）。
    #[must_use]
    pub fn takes_side(&self) -> bool {
        let of_tool = |t: &dyn Tool| t.takes_side(&self.settings, self.typed_value());
        self.takes_point() && !self.aim.is_between() && self.tool.as_deref().is_some_and(of_tool)
    }

    /// 作図領域の点を受け取る段階か。
    fn takes_point(&self) -> bool {
        self.wants_point()
            && !self.wants_entity()
            && !self.wants_raw_text()
            && self.tool.as_ref().is_some_and(|t| t.takes_point())
    }

    /// コンポーネントの編集中か。
    #[must_use]
    pub fn editing(&self) -> Option<&EditSession> {
        self.editing.as_ref()
    }

    /// コンポーネントの編集を終えて定義へ書き戻す。
    ///
    /// 編集中でなければ案内を出すだけ。
    fn end_component_edit(&mut self, doc: &mut Document) {
        let Some(session) = self.editing.take() else {
            self.cmdline
                .error("コンポーネントを編集していません（EDITCOMP で始めます）");
            return;
        };

        // 編集中に保存したファイルは、編集を終えた形をしている（`ToSave`）。そこから変えていなければ、
        // 終えた図面はファイルと同じ。
        let saved = !doc.is_dirty();
        let untouched = session.leave_untouched(doc);
        let mut notes = dimension_notes::Notes::default();
        if untouched {
            self.edit_history.undo();
        } else {
            match session.finish(doc) {
                Ok(dims) => notes = dims,
                Err(reason) => {
                    self.refuse_to_end(&session, &reason, doc);
                    // 編集は続けられるよう、セッションを戻す。
                    self.editing = Some(session);
                    return;
                }
            }
            self.edit_history.push(Some(session.clone()), None);
        }
        if saved {
            doc.mark_saved(None);
        }
        self.cmdline.info(if untouched {
            EDIT_ENDED_UNTOUCHED
        } else {
            EDIT_ENDED
        });
        self.tell_dimensions(notes);
        if let Some(note) = session.moved_to_another_layer(doc) {
            self.cmdline.warn(note);
        }
        let back = unseen::hidden_part(doc, session.entrance(), "を図面に戻しましたが");
        self.tell_unseen(back);
        self.leave_selection();
    }

    /// 編集の内と外を行き来したので、選択を空にする。
    ///
    /// 外で選んであった図形が残ると、中身を消すつもりの Delete で、薄く出ている外の図面が消える（ADR-0079）。
    fn leave_selection(&mut self) {
        self.selection.clear();
        self.previous.clear();
        self.forget_windows();
    }

    /// 編集を終えられない理由を出す。原因の配置があれば、選択して、見える所へ動かす（Issue #142）。
    ///
    /// 画面の外や、ほかの図形に紛れた所へ複写していると、言葉だけでは、どれを消せばよいのか探せない。
    fn refuse_to_end(&mut self, session: &EditSession, reason: &Unfinished, doc: &Document) {
        let culprits = session.cyclic_parts(doc);
        let (found, hidden): (Vec<_>, Vec<_>) = culprits
            .into_iter()
            .partition(|id| selection::is_editable(doc, *id));
        let fix = if found.is_empty() {
            reason.fix()
        } else {
            self.selection.clear();
            self.forget_windows();
            for id in &found {
                self.selection.insert(*id);
            }
            self.view_actions
                .push(ViewAction::Reveal(bounds_of(doc, &found)));
            format!(
                "原因の配置 {} 個を選択しました。Delete で消すか、U で戻して",
                found.len()
            )
        };
        self.cmdline.error(format!(
            "編集を終えられません: {reason}\n  {fix}から {EXIT_COMMAND} してください"
        ));
        let hidden = hidden
            .into_iter()
            .find_map(|id| unseen::hidden_part(doc, id, "が中にありますが"));
        self.tell_unseen(hidden);
    }

    /// 実行中のツールが**生の文字列**を待っているか。
    ///
    /// `true` の間は座標・数値としての解釈も、大文字化も全角の正規化もしない。
    #[must_use]
    pub fn wants_raw_text(&self) -> bool {
        self.tool.as_ref().is_some_and(|t| t.wants_raw_text())
    }

    /// 溜まったビュー操作を取り出す。
    pub fn take_view_actions(&mut self) -> Vec<ViewAction> {
        std::mem::take(&mut self.view_actions)
    }

    /// 溜まった UI 要求を取り出す。
    pub fn take_ui_actions(&mut self) -> Vec<UiAction> {
        std::mem::take(&mut self.ui_actions)
    }

    /// レイヤ操作など、外部から組み立てたコマンドを適用する。
    ///
    /// 図面を変更する経路は `Document::apply` ただ 1 つなので、
    /// レイヤパネルからの操作もここを通す。
    ///
    /// 適用の後に、選択と実行中のツールの前提を確かめる（[`Self::revalidate`]、ADR-0039）。
    /// パネルの開閉は実行中のコマンドを中断しない（ADR-0037）ので、コマンドの途中で
    /// レイヤの削除・ロック・非表示が起きうる。
    ///
    /// 文字の変換中と、打っている文字を図面に置けない間は断る。直している文字のレイヤを固定すると、[`Self::revalidate`] が打った分ごと
    /// 取り消してしまう（変換中でなければ、パネルを押した時点で確定している）。
    pub fn apply_external(&mut self, cmd: Box<dyn cad_core::Command>, doc: &mut Document) {
        if self.refuse_panel_change() {
            return;
        }
        let name = cmd.name();
        // `apply` は消えた図形を選択から外すので、外れた数は適用の前から数える。
        let selected_before = self.selection.len();
        let ids_before = self.selection.to_vec();
        let layers_before = layers_of(&ids_before, doc);
        // `revalidate` はツールを中断することがあるので、実行中だったかは適用の前に見る。
        let was_idle = self.tool.is_none();
        if self.apply(cmd, name, doc) {
            self.end_isolation_if_shown(doc);
        }
        self.revalidate(doc, selected_before);
        if was_idle && name == MOVE_TO_LAYER_COMMAND && !self.note_moved_out(&ids_before, doc) {
            self.note_moved(&ids_before, &layers_before, doc);
        }
    }

    /// 図形をほかのレイヤへ移したことを言う。
    ///
    /// 図形を選んだままレイヤの欄から選ぶと、現在レイヤでなく図形のほうが替わる（ADR-0059 決定 6）。
    /// 黙って移すと、現在レイヤを替えたつもりの人が気づけない。
    fn note_moved(&mut self, ids: &[EntityId], before: &[Option<LayerId>], doc: &Document) {
        let after = layers_of(ids, doc);
        let moved = after.iter().zip(before).filter(|(a, b)| a != b).count();
        let layers = doc.layers();
        let dest = after.first().copied().flatten();
        let (Some(dest), Some(current)) = (
            dest.and_then(|id| layers.get(id)),
            layers.get(layers.current()),
        ) else {
            return;
        };
        if moved > 0 {
            // 薄い字だと見落とす。押した一覧は、作図領域ではなくリボンにある（Issue #155）。
            let note = properties::moved_note(moved, &dest.name, &current.name);
            self.cmdline.push_line(LineKind::Answer, note);
        }
    }

    /// 現在レイヤを切り替える。文字を打っている間に断るのは [`Self::apply_external`] と同じ
    /// （打っている文字が、始めたときと違うレイヤに入る）。
    pub fn set_current_layer(&mut self, layer: LayerId, doc: &mut Document) {
        if self.refuse_panel_change() {
            return;
        }
        let before = doc.revision();
        match doc.set_current_layer(layer) {
            Ok(()) => self.follow_revision(before, doc),
            Err(e) => self.cmdline.error(format!("現在レイヤの切り替え: {e}")),
        }
    }

    /// 文字の変換中か、打っている文字を図面に置けない間なら、理由を言って `true`。
    fn refuse_panel_change(&mut self) -> bool {
        if self.text_entry().is_some_and(TextEntry::is_composing) {
            self.cmdline
                .error("変換中です。確定するか Esc で取り消してからもう一度");
            return true;
        }
        self.refuse_unplaceable()
    }

    /// レイヤへ移した結果、選択から外れた図形があれば案内する（実行中でないときだけ）。
    ///
    /// 実行中は [`Self::revalidate`] が「対象から外しました」と案内するので、ここへは来ない。
    /// 何も実行していないときの選択の入れ替わりは普通は黙っている（ロックのレイヤ操作など）が、
    /// 「選んだ図形をそのレイヤへ移す」操作は、移した本人にとって図形が消えたように見える。
    /// 移し先のレイヤは、外れた図形がいま居るレイヤから分かる（`MoveEntitiesToLayer` は
    /// 移し先を公開していない）。
    ///
    /// 案内したら `true`。
    fn note_moved_out(&mut self, ids_before: &[EntityId], doc: &Document) -> bool {
        let dropped: Vec<&Entity> = ids_before
            .iter()
            .filter(|id| !self.selection.contains(**id))
            .filter_map(|id| doc.entities().get(*id))
            .collect();
        let Some(dest) = dropped
            .first()
            .and_then(|e| doc.layers().get(e.layer))
            .filter(|l| l.locked || !l.visible)
        else {
            return false;
        };
        let text = properties::moved_out_note(dropped.len(), dest);
        self.cmdline.info(text.clone());
        self.drop_note = Some(DropNote {
            doc_revision: doc.revision(),
            selection_revision: self.selection.revision(),
            text,
        });
        true
    }

    /// 図面が入れ替わった（NEW / OPEN）。前の図面の ID を覚えている状態をすべて捨てる。
    ///
    /// 実行中のツール（FILLET の 1 本目など）・選択・コンポーネントの編集は前の図面の ID を
    /// 持っている。残すと、新しい図面で同じ番号になった別の図形を指しうる（ID は図面ごとに
    /// 振り直される）。ADR-0039。
    ///
    /// ほかのパネルのように全フィールドを分解して書かないのは、約 50 のフィールドの半分以上が捨てなくてよい
    /// もの（設定・毎フレーム入れ直すもの・`cancel` が捨てるもの）で、`_` の列に埋もれて捨てる側が読めなくなる
    /// ため。図面の ID・座標・版番号を覚えるフィールドを足したら、ここにも足す。
    pub fn document_replaced(&mut self) {
        self.drop_window_start();
        self.cancel();
        self.breaks.clear();
        self.frames.clear();
        self.enclosed.clear();
        // グリップを掴んでいた場合、`cancel` は選択を残すので明示的に捨てる。
        self.selection.clear();
        self.previous.clear();
        self.forget_windows();
        self.editing = None;
        self.edit_history = EditHistory::default();
        self.isolation = None;
        self.isolations = EditHistory::default();
        self.ended.clear();
        self.menu_layer = None;
        self.menu_path = None;
        // 前の図面のレイヤ名を出した案内は残さない（版番号は新しい図面と重なりうる）。
        self.drop_note = None;
        self.shown_grips.clear();
        self.foretold = None;
        self.drawn_from.clear();
        self.auto_text_height = None;
        self.settings.text.wrap_width = None;
        self.discarded.clear();
        self.latest_point = None;
    }

    /// 実行中のコマンドの外で図面が変わった後に、選択と実行中のツールの前提を確かめる
    /// 唯一の場所（ADR-0039）。各ツールには散らさない。
    ///
    /// - 選択から、削除・ロック・非表示になった図形を外す（選ぶときと同じ判定）
    /// - ツールが覚えている図形（[`Tool::held_entities`]）がどれか編集できなくなっていたら、
    ///   ツールを中断する。消えた ID を `Command` に渡さず、ロックされた図形を変えない
    /// - 選択を対象にするツール（MOVE など）の対象がすべて外れたら中断する。
    ///   一部だけ外れたら、残りで続けて外れた数を案内する
    fn revalidate(&mut self, doc: &Document, selected_before: usize) {
        self.retain_choosable(doc);
        let dropped = selected_before.saturating_sub(self.selection.len());
        let Some(tool) = &self.tool else {
            return;
        };
        let name = tool.name();
        let held_lost = tool
            .held_entities()
            .into_iter()
            .any(|id| !selection::is_editable(doc, id));
        let uses_selection = tool.wants_selection() && !self.awaiting_selection;
        if held_lost || (uses_selection && dropped > 0 && self.selection.is_empty()) {
            self.cancel();
            self.cmdline.error(format!(
                "{}: 対象の図形が削除・ロック・非表示になったため中断しました",
                display_name(name)
            ));
        } else if uses_selection && dropped > 0 {
            self.cmdline.info(format!(
                "{}: 削除・ロック・非表示になった {dropped} 個を対象から外しました",
                display_name(name)
            ));
        } else if self.awaiting_selection && dropped > 0 {
            // 選択待ちは選び直せるので中断しない（全部外れても）。外れたことだけ案内する。
            self.cmdline.info(format!(
                "{}: 削除・ロック・非表示になった {dropped} 個を選択から外しました",
                display_name(name)
            ));
        }
    }

    /// 相対座標入力と垂線・接点スナップの基準となる、直前に確定した点。
    #[must_use]
    pub fn last_point(&self) -> Option<Point2> {
        let of_tool = || self.tool.as_ref().and_then(|t| t.last_point());
        self.aim.first().or_else(of_tool)
    }

    /// `@` の座標を測る点。いまのコマンドにまだ点が無ければ、前のコマンドまでで最後に決めた点。
    pub(super) fn relative_base(&self) -> Option<Point2> {
        self.last_point().or_else(|| self.borrowed_base())
    }

    /// いまのコマンドにまだ点が無いときに借りる、前のコマンドまでで最後に決めた点。
    ///
    /// 図形をつかんだ後（LENGTHEN の端の行き先）は貸さない。その図形から測ると思って打つので、離れた点から
    /// 測ると、思わぬ形になる。
    fn borrowed_base(&self) -> Option<Point2> {
        let holds = |t: &dyn Tool| !t.held_entities().is_empty();
        let is_free = self.last_point().is_none() && !self.tool.as_deref().is_some_and(holds);
        self.latest_point.filter(|_| is_free)
    }

    /// `text` の `@` を、前のコマンドの点から測るなら、どの点かを言う。どこから測ったかは画面に見えない。
    pub(super) fn tell_borrowed_base(&mut self, text: &str) {
        let is_relative = self.typed_coord(text).is_some_and(|c| c.needs_last_point());
        if let Some(p) = self.borrowed_base().filter(|_| is_relative) {
            let at = tools::measure::position(p);
            self.cmdline
                .info(format!("@ は、前の点 {at} から測りました"));
        }
    }

    /// 垂線・接点のスナップの元になる点（[`Tool::snap_base`]）。
    #[must_use]
    pub fn snap_base(&self) -> Option<SnapBase> {
        if self.aim.is_between() {
            // 指すのは 2 点の中点の片方で、ツールの図形が通る点ではない。
            return self.last_point().map(SnapBase::from);
        }
        self.tool.as_ref()?.snap_base()
    }

    /// 寸法入力（長さ・角度、直接距離入力）の基点。実行中のツールが参加していて
    /// 点を待っているときだけ `Some`（[`Tool::dimension_base`]）。
    #[must_use]
    pub fn dimension_base(&self) -> Option<Point2> {
        // 2 点の中点の途中の点は、ツールの基点からの長さでは決まらない。
        if self.awaiting_selection || self.aim.is_between() {
            return None;
        }
        self.tool.as_ref().and_then(|t| t.dimension_base())
    }

    /// 寸法入力の欄に、点ではなく値だけを入れる段階か（[`Tool::takes_distance`]）。
    #[must_use]
    pub fn takes_distance(&self) -> bool {
        !self.awaiting_selection
            && !self.aim.is_between()
            && self.tool.as_ref().is_some_and(|t| t.takes_distance())
    }

    /// 値だけの欄に出す、いまの値（[`Tool::distance_now`]）。
    #[must_use]
    pub fn distance_now(&self, cursor: Option<Point2>, doc: &Document) -> Option<f64> {
        self.tool.as_ref()?.distance_now(cursor, &self.ctx(doc))
    }

    /// 打ちかけの数値。値だけの欄なら、`Tab` で固定した値も。
    fn typed_value(&self) -> Option<f64> {
        let locked = || self.cmdline.dimension_locks()?.length;
        let typed = self.cmdline.typed_number();
        typed.or_else(|| self.takes_distance().then(locked).flatten())
    }

    /// 寸法入力の欄の見せ方（[`Tool::dimension_kind`]）。
    #[must_use]
    pub fn dimension_kind(&self) -> DimKind {
        self.tool
            .as_ref()
            .map_or_else(DimKind::default, |t| t.dimension_kind())
    }

    /// 直交モード・極トラッキングの基準点（[`Tool::tracking_base`]、ADR-0038）。
    /// 点の指定を待っていて、ツールが基準点を持つときだけ `Some`。
    #[must_use]
    pub fn tracking_base(&self) -> Option<Point2> {
        if !self.wants_point() || self.wants_entity() || self.aim.is_between() {
            return None;
        }
        self.tool.as_ref().and_then(|t| t.tracking_base())
    }

    /// キャンバス上のカーソル位置（スナップ・直交・極トラッキングの後、寸法の固定をかける前）を伝える。
    /// 作図領域の外なら `None`。毎フレーム呼ぶ。
    pub fn set_cursor(&mut self, cursor: Option<Point2>) {
        self.cursor = cursor.map(|c| self.on_axis(c));
        self.toward = self.cursor;
    }

    /// グリッドに合わせる**前**の点を、[`Self::set_cursor`] の後に伝える。合わせた後の点が基準点そのものに
    /// なったときの、向きの控え（[`Self::heading_from`]）。
    pub fn set_toward(&mut self, toward: Option<Point2>) {
        self.toward = toward.map(|c| self.on_axis(c));
    }

    /// 決まった向きにだけ動く点なら、`p` からその線へ下ろした足（[`Tool::moves_along`]）。
    fn on_axis(&self, p: Point2) -> Point2 {
        let axis = self.tool.as_ref().and_then(|t| t.moves_along());
        match self.dimension_base().zip(axis) {
            Some((base, axis)) => base + axis * (p - base).dot(axis),
            None => p,
        }
    }

    /// 長さだけを決めたときに、`base` から進む向きの先。見えている線の先と同じ点を使う。グリッドに合わせて
    /// `base` と重なり、向きが無くなったときだけ、合わせる前の点にする。
    fn heading_from(&self, base: Point2) -> Option<Point2> {
        self.cursor.filter(|c| !c.eq_tol(base)).or(self.toward)
    }

    /// 指している点が、グリッドに吸い付いた点か。吸い付いた先にたまたま図形があっても、点として使う。
    pub fn set_on_grid(&mut self, is_on_grid: bool) {
        self.is_on_grid = is_on_grid;
    }

    /// 長さが、打った値か固定した値で決まっていて、グリッドに合わせないか。
    ///
    /// 打ちかけの長さでは、合わせたままにする。吸い付いて水平に見えていた線が、打ち始めた途端に手のずれの
    /// ぶん傾くため。
    #[must_use]
    pub fn has_set_length(&self) -> bool {
        let locks = self.cmdline.dimension_locks();
        locks.is_some_and(|l| l.length.is_some())
            || (self.typed_value().is_some()
                && (self.takes_distance() || self.click_confirms_typed()))
    }

    /// `to` を指したときに長さだけを使う段階なら、その長さの始まり（[`Tool::length_from`]）。
    #[must_use]
    pub fn length_from(&self, to: Point2) -> Option<Point2> {
        if !self.wants_point() || self.wants_entity() || self.aim.is_between() {
            return None;
        }
        self.tool.as_ref().and_then(|t| t.length_from(to))
    }

    /// カーソルが吸い付いている点の種類を伝える。毎フレーム、[`Self::set_cursor`] といっしょに呼ぶ。
    pub fn set_snapped(&mut self, snapped: Option<SnapKind>) {
        self.snapped = snapped;
    }

    /// クリックしたら指すことになる図形と、その位置を伝える（ホバーの強調と同じもの）。毎フレーム呼ぶ。
    pub fn set_pointed(&mut self, pointed: Option<(EntityId, Point2)>) {
        self.pointed = pointed;
    }

    /// 寸法入力の、固定した値と打ちかけの値。効かない段階では `None`。
    #[must_use]
    pub fn dimension_values(&self) -> Option<dimension::DimValues> {
        self.dimension_base()?;
        self.cmdline.dimension_values(self.dimension_kind())
    }

    /// 打ちかけの文字があるときのクリックを、その位置の点や指した図形にしない段階か。
    ///
    /// 位置や図形を使うと、打った文字が次の段階や次のコマンドに残る。値として読めればその値で決め、読めなければ
    /// 断る（[`Self::settle_typed`]）。名前や文字そのものを打つ段階は含まない（図形を指せる段階なら含む）。
    #[must_use]
    pub fn settles_typed(&self) -> bool {
        let Some(tool) = self.tool.as_deref().filter(|_| self.wants_point()) else {
            return false;
        };
        let is_free = tool.wants_raw_text() || tool.keeps_words_as_typed();
        self.text_entry().is_none()
            && (tool.click_confirms_typed() || tool.wants_entity() || !is_free)
    }

    /// 打ちかけの値があるときのクリックを、その値の確定にするか。[`Tool::click_confirms_typed`] の段階と、
    /// 値か答えだけを聞いていて、クリックにほかの意味が無い段階（FILLET の半径など）。
    #[must_use]
    pub fn click_confirms_typed(&self) -> bool {
        let Some(tool) = self.tool.as_deref().filter(|_| self.wants_point()) else {
            return false;
        };
        let is_free = tool.wants_raw_text() || tool.keeps_words_as_typed();
        let only_asks = !tool.takes_point() && !tool.wants_entity() && !is_free;
        !self.aim.is_between() && (tool.click_confirms_typed() || only_asks)
    }

    /// 打ちかけの文字があるので、図形を指すクリックを受け付けないなら、その理由。
    fn typed_refusal(&self) -> Option<String> {
        let is_read = self.cmdline.has_input() && !self.cmdline.is_composing();
        (is_read && self.settles_typed() && !self.click_confirms_typed())
            .then(|| self.why_typed_blocks())
    }

    /// 打ちかけの文字を、クリックでは決められない理由と、次にすること。
    fn why_typed_blocks(&self) -> String {
        let text = self.cmdline.input();
        if let Some(Err(why)) = self.sum_of(text) {
            return why;
        }
        // 図形や囲まれた所を指す段階で使う数字は、値だけの欄（OFFSET の距離）のものしかない。
        let region = self.tool.as_deref().and_then(Tool::region_asked);
        let is_unused = self.cmdline.typed_number().is_some()
            && (self.wants_entity() || self.takes_shapes() || region.is_some())
            && !self.takes_distance()
            && !self.wants_raw_text();
        if is_unused {
            let target = region.map_or("図形".to_owned(), |name| format!("{name}の中"));
            return format!(
                "打った数字はまだ使いません。Esc で消してから{target}をクリックしてください"
            );
        }
        format!("「{text}」が打ちかけです。Enter で決めるか、Esc で消してからクリックしてください")
    }

    /// 打ちかけの文字があるときの `Esc` が、何かをやめる代わりに、文字だけを消すか。
    ///
    /// 始めから入れてある文字は、消さずに元へ戻す（`CommandLine::offer_text`）。
    #[must_use]
    pub fn escape_clears_typed(&self) -> bool {
        // 囲みの途中も、文字が先で、囲みは次の `Esc`。
        let can_drop = self.tool.is_some() || self.window_start().is_some();
        can_drop && self.text_entry().is_none()
    }

    /// カーソルの位置が基点と同じでも、点が決まるか（長さか、幅と高さの両方が決まっている）。
    #[must_use]
    pub fn has_set_size(&self) -> bool {
        self.dimension_values()
            .is_some_and(dimension::DimValues::has_size)
    }

    /// 長さの決まった線の向きを決める点。グリッドに合わせて `base` と重なったときは、合わせる前の点
    /// （`Enter` で決めるときの [`Self::heading_from`] と同じ）。
    fn direction_of(&self, p: Point2, base: Point2) -> Point2 {
        let raw = self
            .toward
            .filter(|_| p.eq_tol(base) && self.has_set_size());
        raw.unwrap_or(p)
    }

    /// 寸法入力で固定した値（錠前）と打ちかけの値で、クリックした点を拘束する。
    ///
    /// ラバーバンド（[`Self::rubber_band`]）と同じ `DimKind::constrain` を通すので、
    /// 見えている線の先とクリックで入る点が一致する。
    /// 参加していない・欄が出ていない・固定が無いときはそのまま返す。
    ///
    /// # Errors
    ///
    /// 固定値からは点が決まらないとき（角度だけ固定してカーソルが反対側にある等）。
    /// 呼び出し側は点を入れずにエラーを出す（`Enter` と同じ扱い）。
    pub fn constrain(&self, p: Point2) -> Result<Point2, dimension::DimError> {
        let p = self.on_axis(p);
        match (self.dimension_base(), self.dimension_values()) {
            (Some(base), Some(values)) => {
                let p = self.direction_of(p, base);
                self.dimension_kind().constrain(base, p, values)
            }
            _ => Ok(p),
        }
    }

    /// ラバーバンドの先。点が決まらないときは基点に縮める（[`DimKind::rubber_band`]）。
    #[must_use]
    pub fn rubber_band(&self, p: Point2) -> Point2 {
        let p = self.on_axis(p);
        match (self.dimension_base(), self.dimension_values()) {
            (Some(base), Some(values)) => {
                let p = self.direction_of(p, base);
                self.dimension_kind().rubber_band(base, p, values)
            }
            _ => p,
        }
    }

    fn ctx<'a>(&'a self, doc: &'a Document) -> ToolCtx<'a> {
        ToolCtx {
            doc,
            selection: &self.selection,
            layer: doc.layers().current(),
            crossing_rects: &self.crossing_rects,
            crossed: &self.crossed,
            settings: self.settings,
            first_text_height: self.first_text_height(),
            px_len: self.px_len,
            editing: self.editing.as_ref(),
            typed: self.typed_value(),
            cursor: self.cursor,
            drawn_from: &self.drawn_from,
            snapped: self.snapped,
            is_midpoint: self.aim.is_between(),
            pointed: self.pointed,
            offsets: &self.offsets,
            breaks: &self.breaks,
            frames: &self.frames,
            enclosed: &self.enclosed,
            hatch: self.hatch,
            shift: self.shift,
        }
    }

    /// `Shift` を押しているか。毎フレーム伝える（クリックは、押したときの値で上書きする）。
    pub fn set_shift(&mut self, shift: bool) {
        self.shift = shift;
    }

    /// ラバーバンドが、選択中の図形を平行移動しただけのものなら、その量。[`Self::try_preview`] の代わりに使える。
    #[must_use]
    pub fn moves_selection_by(&self, cursor: Option<Point2>) -> Option<Vec2> {
        // 座標が f64 からあふれて断ることのない長さ。
        const FAR: f64 = 1.0e15;
        let near = |by: &Vec2| by.len() < FAR;
        if let Some(paused) = &self.paused {
            return paused.moves_selection_by().filter(near);
        }
        let is_plain = !self.awaiting_selection && self.middle(cursor).is_none();
        let tool = self.tool.as_ref().filter(|_| is_plain)?;
        tool.moves_selection_by(cursor?).filter(near)
    }

    /// ラバーバンド。カーソル位置に応じた確定前の図形。
    ///
    /// # Errors
    ///
    /// 値が大きすぎて、決めても断られる形になるとき。その理由。
    pub fn try_preview(
        &self,
        cursor: Option<Point2>,
        doc: &Document,
    ) -> Result<Vec<Geometry>, String> {
        if let Some(paused) = &self.paused {
            return Ok(paused.preview(&self.ctx(doc)));
        }
        let Some(tool) = self.tool.as_ref().filter(|_| !self.awaiting_selection) else {
            return Ok(Vec::new());
        };
        let Some(c) = cursor else {
            // 作図領域の外でも、引き終えた区間は出しておく。消えると、失ったように見える。
            return Ok(tool.drawn().into_iter().collect());
        };
        let to = self.aimed(c);
        let mut shapes = tool.preview(to, &self.ctx(doc));
        shapes.extend(self.aim_preview(c));
        if let Some(grip) = tool.grip() {
            shapes.extend(self.dimensions_to_follow(doc, || grip.reshaped(to)));
        }
        check_range(&shapes, doc)?;
        Ok(shapes)
    }

    /// 図形を `changed` の形にしたら付いてくる寸法の、動いた後の形。引いている間に見せる。
    ///
    /// 付いてこない設定のときと、毎フレーム求めるには重い図面では空（[`follow_limit`]）。
    pub fn dimensions_to_follow(
        &self,
        doc: &Document,
        changed: impl FnOnce() -> Vec<(EntityId, Geometry)>,
    ) -> Vec<Geometry> {
        if !self.settings.dimensions_follow || !follow_limit::is_small(doc) {
            return Vec::new();
        }
        let followed = dimensions_after(doc, &changed()).into_iter();
        followed.map(|d| Geometry::Dimension(Box::new(d))).collect()
    }

    /// 画面に出るラバーバンド（[`Self::try_preview`]）。断るときは何も出ない。
    #[cfg(test)]
    pub fn preview(&self, cursor: Option<Point2>, doc: &Document) -> Vec<Geometry> {
        self.try_preview(cursor, doc).unwrap_or_default()
    }

    /// 画面に出る、決めた後の形（[`Self::try_outcome`]）。断るときは何も出ない。
    #[cfg(test)]
    pub fn outcome(&self, cursor: Option<Point2>, doc: &Document) -> Option<EntityPreview> {
        self.try_outcome(cursor, doc).unwrap_or_default()
    }

    /// いま決めたら図面がどう変わるか（[`Tool::outcome`]）。
    ///
    /// # Errors
    ///
    /// [`Self::try_preview`] と同じ。
    pub fn try_outcome(
        &self,
        cursor: Option<Point2>,
        doc: &Document,
    ) -> Result<Option<EntityPreview>, String> {
        let tool = self.tool.as_ref().filter(|_| !self.awaiting_selection);
        let outcome = tool.and_then(|t| t.outcome(cursor.map(|c| self.aimed(c)), &self.ctx(doc)));
        if let Some(change) = &outcome {
            check_range(change.added.iter().chain(&change.made), doc)?;
        }
        Ok(outcome)
    }

    /// ラバーバンドを見せている間、描かない図形（[`Tool::replaced`]）。
    #[must_use]
    pub fn replaced(&self, doc: &Document) -> Option<EntityId> {
        let tool = self.tool.as_ref().filter(|_| !self.awaiting_selection);
        tool?.replaced(&self.ctx(doc))
    }

    /// ラバーバンドといっしょに見せる、位置合わせの線（[`Tool::guides`]）。
    #[must_use]
    pub fn guides(&self, cursor: Option<Point2>, doc: &Document) -> Vec<Line> {
        let (Some(tool), Some(c), false) = (self.tool.as_ref(), cursor, self.awaiting_selection)
        else {
            return Vec::new();
        };
        tool.guides(self.aimed(c), &self.ctx(doc))
    }

    /// カーソルの所の、囲まれた所を求め直す。[`Self::set_pointed`] の後に毎フレーム呼ぶ。
    ///
    /// カーソルが止まるのを待っているなら、あと何秒で求めるかを返す。
    pub fn follow_region(&self, cursor: Option<Point2>, doc: &Document, now: f64) -> Option<f64> {
        if !self.aims_at_region() {
            self.enclosed.rest(doc.revision());
            return None;
        }
        // 図形を指していれば、クリックで決まるのはその図形になる。打ちかけの文字があれば、クリックは断られる。
        let is_aimed = self.pointed.is_none() && self.typed_refusal().is_none();
        let cursor = cursor.filter(|_| is_aimed);
        self.enclosed.follow(cursor, doc, now)
    }

    /// 薄く塗って見せる所（[`Tool::tints`]）。
    #[must_use]
    pub fn tints(&self, cursor: Option<Point2>, doc: &Document) -> Vec<Tinted> {
        let tool = self.tool.as_ref().filter(|_| !self.awaiting_selection);
        // クリックが断られるなら、そこを指したことにはならない。
        let cursor = cursor.filter(|_| self.typed_refusal().is_none());
        tool.map_or_else(Vec::new, |t| t.tints(cursor, &self.ctx(doc)))
    }

    /// 線が届いていないと分かった所（[`Enclosed::gap`]）。
    #[cfg(test)]
    pub(crate) fn region_gap(&self) -> Option<Gap> {
        self.enclosed.gap()
    }

    /// 印を付けて見せる、線の届いていない所。囲まれた所のものと、実行中のコマンドのもの（[`Tool::gaps`]）。
    #[must_use]
    pub fn gaps(&self) -> Vec<Gap> {
        let own = self.tool.as_ref().map_or(&[][..], |t| t.gaps());
        let mut gaps = self.enclosed.marks();
        gaps.extend(own);
        gaps
    }

    /// 印を付けて見せる、いま決めたら埋まる所（[`Tool::bridged_gaps`]）。
    #[must_use]
    pub fn bridged_gaps(&self) -> &[Gap] {
        self.tool.as_ref().map_or(&[], |t| t.bridged_gaps())
    }

    /// 塗りの模様を使うコマンドの途中か（[`Tool::uses_hatch_pattern`]）。
    #[must_use]
    pub fn uses_hatch_pattern(&self) -> bool {
        self.tool.as_ref().is_some_and(|t| t.uses_hatch_pattern())
    }

    /// 塗りの模様。次に塗るまでは、図面の何も変わらない。
    pub fn hatch_settings_mut(&mut self) -> &mut HatchSettings {
        &mut self.hatch
    }

    /// 画面の 1px に当たる図面の長さ。
    #[must_use]
    pub fn px_len(&self) -> f64 {
        self.px_len
    }

    /// ラバーバンドの形を決めている、いまの値（[`Tool::readout`]）。
    #[must_use]
    pub fn readout(&self, cursor: Option<Point2>, doc: &Document) -> Option<String> {
        let cursor = self.aimed(cursor?);
        self.tool.as_ref()?.readout(cursor, &self.ctx(doc))
    }

    /// 時刻 `now` に画面へ出す [`Self::readout`]。断った理由がカーソル横に出ている間は、同じ文を並べない。
    #[must_use]
    pub fn readout_at(&self, cursor: Option<Point2>, doc: &Document, now: f64) -> Option<String> {
        let text = self.readout(cursor, doc)?;
        let Some(told) = self.cmdline.error_beside_cursor(now) else {
            return Some(text);
        };
        let lines: Vec<_> = text.lines().filter(|line| *line != told).collect();
        (!lines.is_empty()).then(|| lines.join("\n"))
    }

    /// OFFSET の形を計算した回数。
    #[cfg(test)]
    pub(crate) fn offset_runs(&self) -> u32 {
        self.offsets.runs.get()
    }

    /// BREAK の形を計算した回数。
    #[cfg(test)]
    pub(crate) fn break_runs(&self) -> u32 {
        self.breaks.runs.get()
    }

    /// 部品を枠だけで見せる境目を数えた回数。
    #[cfg(test)]
    pub(crate) fn frame_runs(&self) -> u32 {
        self.frames.runs.get()
    }

    /// 囲まれた所を調べる線の数の上限を、小さくする。
    #[cfg(test)]
    pub(crate) fn limit_region_lines(&mut self, most: usize) {
        self.enclosed = Enclosed::with_most(most);
    }

    /// いまのクリックで、吸い付いた点を使うか（[`Tool::uses_snapped`]）。
    #[must_use]
    pub fn uses_snapped(&self, doc: &Document) -> bool {
        let pointed = self.tool.as_ref().zip(self.pointed);
        pointed.is_none_or(|(tool, (id, _))| tool.uses_snapped(id, &self.ctx(doc)))
    }

    /// `target` をクリックする前に知らせること（[`Tool::entity_note`]）。
    pub fn entity_note(&self, target: &ClickTarget, doc: &Document) -> Option<String> {
        let tool = self.tool.as_ref()?;
        match target {
            ClickTarget::Entity { .. } if self.typed_refusal().is_some() => None,
            ClickTarget::Entity { id, at } => tool.entity_note(*id, *at, &self.ctx(doc)),
            ClickTarget::Select(ids) if self.awaiting_selection => tool.selection_note(ids, doc),
            _ => None,
        }
    }

    /// 実行中のコマンドが覚えている部分（[`Tool::held_parts`]）。印を付けておく。
    #[must_use]
    pub fn held_parts(&self, doc: &Document) -> Vec<Geometry> {
        let tool = self.tool.as_ref();
        tool.map_or_else(Vec::new, |t| t.held_parts(&self.ctx(doc)))
    }

    // ---- コマンドラインからの入力 -----------------------------------------

    /// 打った文字が「元に戻す」か。名前や中身を打つ段階では、`U` も文字なので違う。
    pub(crate) fn is_undo_word(&self, text: &str) -> bool {
        let word = coord::normalize_ascii(text).trim().to_uppercase();
        tools::immediate(&word) == Some(Immediate::Undo) && !self.wants_raw_text()
    }

    /// コマンドラインの確定操作を処理する。
    pub fn handle_submission(&mut self, submission: Submission, doc: &mut Document) {
        let entered = self.cmdline.take_entered_number();
        let pressed = self.pressed_text.take();
        if let Submission::Text(text) = &submission {
            if self.is_undo_word(text) && self.undo_window_start() {
                self.cmdline.push_line(LineKind::Input, format!("> {text}"));
                return;
            }
        }
        if submission != Submission::None {
            self.drop_window_start();
        }
        self.settle_submission(submission, doc);
        self.follow_drawing(doc);
        // カーソルが図面の上に無いと、打った長さの向きや、置く側が決まらずに断られる。図面の上へ戻って
        // `Enter` を押せるように、打った文字を残す。ほかの理由で断られた数字は、残すと次に打つ字とつながる。
        let entered = entered.filter(|_| self.cmdline.lacks_cursor());
        let is_stuck = self.cursor.is_none() && self.cmdline.is_refused();
        let kept = pressed.or(entered).filter(|_| is_stuck);
        if let Some(text) = kept.filter(|_| !self.cmdline.has_input()) {
            self.cmdline.put_back(text);
        }
    }

    fn settle_submission(&mut self, submission: Submission, doc: &mut Document) {
        match submission {
            Submission::None => {}
            Submission::Cancel => {
                if self.resume(doc) || self.drop_aim() {
                    // 挟んだ ZOOM か、次の 1 点の決め方だけをやめた。
                } else if self.tool.as_deref().is_some_and(|t| t.asks_option()) {
                    self.step_back(doc);
                } else {
                    if self.tool.is_none() {
                        // 何もしていないときの `Esc` は、画面を片付ける。
                        self.enclosed.forget_marks();
                    }
                    self.interrupt(doc);
                }
            }
            Submission::Empty => {
                self.handle_empty_enter(doc);
                // `Enter` は押し続けられる。同じ断りが並ぶと、前の行が押し流される（Issue #140）。
                self.cmdline.merge_repeated_error();
            }
            Submission::Text(text) => {
                self.cmdline.push_line(LineKind::Input, format!("> {text}"));
                self.handle_text(&text, doc);
            }
            Submission::Dimension(values) => {
                self.cmdline.push_line(
                    LineKind::Input,
                    format!("> {}", self.dimension_kind().describe(values)),
                );
                self.handle_dimension(values, doc);
            }
        }
    }

    /// 打たれた文字が式なら、答えを履歴に残すか、計算できない理由を出して入力欄へ戻す（ADR-0073）。
    ///
    /// `field` … 数値が入る欄。答えの行に名前を添える。
    fn settle_sum(&mut self, text: &str, field: Option<Field>) -> Sum {
        match self.sum_of(text) {
            None => Sum::NotOne,
            Some(Ok(answer)) => {
                let field = field.filter(|_| calc::number(text).is_some());
                let name = field.map(|f| self.dimension_kind().name(f));
                self.cmdline.info(answer_line(name, text, &answer));
                Sum::Told
            }
            Some(Err(why)) => {
                self.cmdline.error(why);
                self.cmdline.put_back(text.to_owned());
                Sum::Refused
            }
        }
    }

    /// `text` が式で、いまの段階で計算してよければ、答えか、計算できない理由。
    fn sum_of(&self, text: &str) -> Option<Result<String, String>> {
        let tool = self.tool.as_deref()?;
        if self.awaiting_selection || tool.wants_raw_text() || tool.reads_ratio(text) {
            return None;
        }
        // 文字（TEXT）の位置を聞く段階では、`100/200` はこれから置く文字。座標だけを計算する。
        if tool.keeps_words_as_typed() && !matches!(calc::read_coord(text), Ok(Some(_))) {
            return None;
        }
        calc::answer(text)
    }

    /// 打ちかけの式の答え。式でなければ（計算できなくても）`None`。
    #[must_use]
    pub fn typed_answer(&self) -> Option<String> {
        self.sum_of(self.cmdline.typed_text()?)?.ok()
    }

    /// 打った座標。式も、いまの段階で計算してよければ読む。
    fn typed_coord(&self, text: &str) -> Option<CoordInput> {
        match self.sum_of(text) {
            Some(_) => calc::read_coord(text).ok()?.map(|(c, _)| c),
            None => coord::parse(text),
        }
    }

    /// 寸法入力の欄で確定された値を点にしてツールへ送る。
    fn handle_dimension(&mut self, values: dimension::DimValues, doc: &mut Document) {
        if let Some(distance) = values.length.filter(|_| self.takes_distance()) {
            self.feed_tool(StepInput::Number(distance), doc);
            return;
        }
        let Some(base) = self.dimension_base() else {
            // 確定までの間にツールが終わった（同じフレームのクリックなど）。
            self.cmdline.error("いまは長さ・角度で点を指定できません");
            return;
        };
        // 角度だけ・幅だけなら、見えている線の先（グリッドに合わせた長さ）で決める。
        let cursor = if values.has_size() {
            self.heading_from(base)
        } else {
            self.cursor
        };
        match self.dimension_kind().resolve(base, cursor, values) {
            Ok(p) => self.feed_tool(StepInput::Point(p), doc),
            Err(e) => self.cmdline.error(self.dimension_kind().explain(e)),
        }
    }

    /// 利用者が途中でやめた（`Esc`。ほかのコマンドを始めるボタンも同じ）。
    ///
    /// 描きかけのうち、もう形になっている分があれば図面に残してから（[`Tool::keep_on_cancel`]）、
    /// [`Self::cancel`] する。
    fn interrupt(&mut self, doc: &mut Document) {
        self.put_back_paused();
        self.cmdline.dismiss_error();
        let kept = self.tool.as_ref().and_then(|tool| {
            let (cmd, note) = tool.keep_on_cancel(&self.ctx(doc))?;
            Some((cmd, note, tool.name()))
        });
        if let Some((cmd, note, name)) = kept {
            let shown = unseen::Before::new(doc, []);
            if self.apply(cmd, name, doc) {
                self.cmdline.info(note);
                self.tell_unseen(shown.note(doc));
                // 残したので「取り消し」とは言わない。
                self.end_tool();
            }
        }
        self.cancel();
    }

    /// 図面を入れ替える・終わる操作（新規・開く・終了）の前に、描きかけのうち形になっている分を
    /// 図面に残す。残すものがあれば `Esc` と同じ（[`Self::interrupt`]）で、無ければ何もしない。
    ///
    /// **未保存かを見る前に呼ぶこと。** 残した分も未保存の変更なので、確認が出て、「保存する」で書いた
    /// ファイルにも入る（Issue #140）。残すものの無いコマンドまで中断すると、確認の窓を閉じて戻っても、
    /// LINE などの続きが引けなくなる。
    pub fn keep_drawn(&mut self, doc: &mut Document) {
        if self.has_drawn_to_keep(doc) {
            self.interrupt(doc);
        }
    }

    /// 描きかけのポリラインの、引き終えた分。自動保存の控えにだけ入れる。
    #[must_use]
    pub fn drawn(&self, doc: &Document) -> Option<Entity> {
        let geom = self.tool.as_ref()?.drawn()?;
        geom.validate().ok()?;
        Some(Entity::new(geom, self.ctx(doc).layer))
    }

    /// 描きかけのうち、形になっているのに、まだ図面に入っていない分があるか（[`Tool::keep_on_cancel`]）。
    #[must_use]
    pub fn has_drawn_to_keep(&self, doc: &Document) -> bool {
        let keeps = |tool: &dyn Tool| tool.keep_on_cancel(&self.ctx(doc)).is_some();
        let tool = self.paused.as_ref().map(zoom_midway::Paused::tool);
        tool.or(self.tool.as_deref()).is_some_and(keeps)
    }

    /// 実行中コマンドを中断し、選択を解除する。
    ///
    /// **グリップを掴んでいる間は、グリップだけを取り消して選択は残す**（Issue #30 ユーザー判断 3）。
    /// 選択の解除は次の `Esc`（何も実行していないときの `Esc`）。リボンやコマンド名で別のコマンドを
    /// 始めたときも同じ経路で取り消すので、選択を残したまま MOVE などへ移れる。
    pub fn cancel(&mut self) {
        self.put_back_paused();
        let gripping = self.is_gripping();
        self.stop_tool();
        if !gripping {
            self.drop_selection();
        }
    }

    /// 空のまま確定された場合。
    fn handle_empty_enter(&mut self, doc: &mut Document) {
        if self.awaiting_selection {
            self.finish_selection(doc);
            return;
        }
        if self.refuse_enter_between() {
            return;
        }
        // グリップを掴んでいる間の空の Enter は取り消し（選択は残る）。GRIP は再実行の対象にならない。
        if self.is_gripping() {
            self.cancel();
            return;
        }
        if self.tool.is_some() {
            self.feed_tool(StepInput::Enter, doc);
            return;
        }
        // 実行中コマンドが無ければ直前のコマンドを再実行する。
        match self.cmdline.last_command() {
            Some(name) => {
                let name = name.to_owned();
                self.cmdline.push_line(LineKind::Input, format!("> {name}"));
                self.start(&name, doc);
            }
            None => self.cmdline.info("再実行できるコマンドがありません"),
        }
    }

    /// 文字列が確定された場合。
    fn handle_text(&mut self, text: &str, doc: &mut Document) {
        // コマンドの途中でも、中断せずに一覧を出す（名前や文字を打つ段階では、打った文字のまま）。
        let is_help = || tools::immediate(&coord::normalize_ascii(text)) == Some(Immediate::Help);
        if !self.wants_raw_text() && is_help() {
            self.run_immediate(Immediate::Help, doc);
            return;
        }
        if self.awaiting_selection {
            // 全選択だけは選択待ちのまま受け付ける（Ctrl+A と同じ。ERASE → SELECTALL → Enter で
            // 全部を消せる）。ほかの文字入力は受け付けない（誤操作を防ぐ）。
            // `ALL` も同じ（AutoCAD の習慣。選択待ちの間だけ。Issue #74 の 2）。
            if tools::immediate(text) == Some(Immediate::SelectAll)
                || text.trim().eq_ignore_ascii_case(SELECT_ALL_WORD)
            {
                self.select_all(doc);
                return;
            }
            if self.handle_recall_word(text, doc) {
                return;
            }
            // `U` は最後のクリック・矩形 1 回ぶんを戻す（Ctrl+Z と同じ）。
            if self.handle_step_word(text, doc) || self.handle_zoom_word(text) {
                return;
            }
            self.cmdline
                .error("選択中です。オブジェクトをクリックするか Enter で確定してください");
            return;
        }

        // 点の決め方の途中でも、グリップを掴んでいても、見る範囲だけは変えられる。
        if self.handle_transparent(text) || self.handle_aim_text(text, doc) {
            return;
        }

        if self.is_gripping() {
            self.handle_grip_text(text, doc);
            return;
        }

        if self.tool.is_some() {
            // 名前や式を待っているツールには、打った文字列をそのまま渡す。
            // 大文字化や全角の正規化を通すと `if` が `IF` になり、
            // `データー` の長音が `-` に直されて壊れる。
            if self.wants_raw_text() {
                self.feed_tool(StepInput::Word(text.to_owned()), doc);
                return;
            }
            // `U` / `UNDO` はどのツールでも「1 手戻る」（ADR-0052）。ツールへは渡さない。
            // 生の文字列を待っている段階（上）では、名前や式の 1 文字なので奪わない。
            if self.handle_step_word(text, doc)
                || self.note_already_selected(text)
                || self.handle_zoom_word(text)
            {
                return;
            }
            let field = self.dimension_kind().fields()[0];
            let sum = self.settle_sum(text, self.dimension_base().map(|_| field));
            if sum == Sum::Refused {
                return;
            }
            // 直接距離入力。寸法入力に参加しているツールで数値 1 つだけなら、
            // 基点からカーソル方向へその長さの点にする。動的入力のオン/オフに関係なく効く。
            // 参加していないツール（ROTATE の角度など）では数値の意味を変えない。
            //
            // 「数値 1 つ」の判定は欄の表示と同じ `dimension::classify` を使う。
            // `coord::parse_number` は `1e3` も 1000 と読むが、欄は `1e3` を数値以外として
            // 通常の入力欄に戻すので、表示と結果が食い違う。
            let number = match dimension::classify(text) {
                dimension::BufferKind::Number(n) => Some(n),
                _ => None,
            };
            if let (Some(_), Some(value)) = (self.dimension_base(), number) {
                let values = dimension::DimValues::default().with(field, value);
                self.handle_dimension(values, doc);
                return;
            }
            let as_typed = |tool: &dyn Tool| tool.keeps_words_as_typed();
            let as_typed = self.tool.as_deref().is_some_and(as_typed);
            let input = Self::interpret(text, self.relative_base(), sum == Sum::Told);
            if input.is_ok() {
                self.tell_borrowed_base(text);
            }
            match input {
                Ok(StepInput::Word(_)) if as_typed => {
                    self.feed_tool(StepInput::Word(text.to_owned()), doc);
                }
                Ok(input) => self.feed_tool(input, doc),
                Err(msg) => self.cmdline.error(msg),
            }
            return;
        }

        self.start(text, doc);
    }

    /// 実行中に打たれた `U` / `UNDO`・`REDO` なら処理して `true`（ADR-0052）。全角でもよい。
    fn handle_step_word(&mut self, text: &str, doc: &mut Document) -> bool {
        match tools::immediate(&coord::normalize_ascii(text)) {
            Some(cmd @ (Immediate::Undo | Immediate::Redo)) => {
                self.run_immediate(cmd, doc);
                true
            }
            _ => false,
        }
    }

    /// グリップを掴んでいる間に打たれた文字列（Issue #30）。
    ///
    /// - 数値 1 つ … 直接距離入力（基点から、カーソルの向きにその長さ。基点は形の基準）
    /// - 座標（`100,50` / `@10,0` / `@100<45`）… その点へ動かす。`@` は掴んだ点の元の位置から
    /// - `U` / `UNDO` … グリップを取り消す（図面の Undo はしない。選択は残る）
    /// - コマンド名 … グリップを取り消して（選択は残して）そのコマンドを始める。リボンと同じ
    /// - それ以外 … 「点を指定するか Esc」
    fn handle_grip_text(&mut self, text: &str, doc: &mut Document) {
        if self.settle_sum(text, Some(Field::Length)) == Sum::Refused {
            return;
        }
        if let (Some(base), dimension::BufferKind::Number(length)) =
            (self.dimension_base(), dimension::classify(text))
        {
            match dimension::direct_distance(base, self.heading_from(base), length) {
                Ok(p) => self.feed_tool(StepInput::Point(p), doc),
                Err(e) => self.cmdline.error(self.dimension_kind().explain(e)),
            }
            return;
        }
        if let Some(c) = self.typed_coord(text) {
            if let Some(p) = c.resolve(self.last_point()) {
                self.feed_tool(StepInput::Point(p), doc);
                return;
            }
        }
        let word = coord::normalize_ascii(text).trim().to_uppercase();
        if word == "U" || word == "UNDO" {
            self.cancel();
        } else if let Some(cmd) = tools::immediate(&word).filter(|c| c.keeps_running_command()) {
            // パネルの開閉と保存は、リボンと同じく掴んだまま（ADR-0037 決定 3）。
            // REDO は「コマンドの途中ではやり直せません」と案内するだけ（ADR-0052）。
            self.run_immediate(cmd, doc);
        } else if tools::lookup(&word).is_some() {
            self.cancel();
            self.start(&word, doc);
        } else {
            self.cmdline
                .error("点を指定するか Esc で取り消してください");
        }
    }

    /// ツールへの入力を解釈する。座標 → 数値 → キーワードの順に試す。
    ///
    /// 相対座標なのに基準点が無い場合だけはエラーを返す。
    /// ここでキーワード扱いに落とすと「不明なオプション」という的外れな案内になるため。
    ///
    /// `calculates` … 式を計算してよいか（[`Self::settle_sum`]）。
    fn interpret(text: &str, last: Option<Point2>, calculates: bool) -> Result<StepInput, String> {
        let (coord, number) = if calculates {
            let coord = calc::read_coord(text)?.map(|(c, _)| c);
            (coord, calc::number(text))
        } else {
            (coord::parse(text), coord::parse_number(text))
        };
        if let Some(c) = coord {
            if let Some(p) = c.resolve(last) {
                return Ok(StepInput::Point(p));
            }
            if c.needs_last_point() {
                return Err("基準となる直前の点がないため、相対座標は使えません".to_owned());
            }
        }
        if let Some(n) = number {
            return Ok(StepInput::Number(n));
        }
        Ok(StepInput::Word(
            coord::normalize_ascii(text).trim().to_uppercase(),
        ))
    }

    /// UI のボタン（リボン）からコマンドを名前で始める。**コマンド名を打つのと同じ扱い**。
    ///
    /// - 実行中のコマンド（選択待ちを含む）があれば、`Esc` と同じく中断してから始める
    ///   （AutoCAD と同じ）。文字列として `handle_text` へ流すと、実行中のツールに
    ///   「オプション」と解釈されるので、テキストの経路には流さない
    /// - 何も実行していなければ選択は残す。選んでから MOVE を押す使い方
    ///   （名詞 → 動詞）を、名前を打ったときと同じく効かせるため
    /// - 履歴に `> LINE` を残し、空 `Enter` での再実行の対象にする（`start` が覚える）
    /// - コマンドラインに打ちかけの文字があれば捨てる。押したコマンドと無関係なので
    ///
    /// 例外がある（PR #32 のレビューほか）。
    /// - **変換中（IME）は何もしない。** バッファには未確定の文字列が入っていて、捨てると
    ///   入力欄が「変換中」のまま空になり、以後の Enter が効かなくなる（ADR-0002）。
    ///   確定か取り消しを促すエラーだけを出す
    /// - **パネルを開閉するだけのコマンド（LAYER / COMPONENTS / PROPERTIES）と保存は実行中のコマンドを中断しない**
    ///   （[`Immediate::keeps_running_command`]）。実行中のツール・選択・打ちかけの文字は
    ///   そのままで、再実行の対象も実行中のコマンドのまま変えない
    /// - **選択待ち（「オブジェクトを選択」）の SELECTALL は中断せずに選び足す**（Ctrl+A と同じ。
    ///   ADR-0044）。点や値の入力中に押したときは、ほかのボタンと同じく中断してから全選択する
    /// - **UNDO は実行中のコマンドを 1 手戻す**（Ctrl+Z・打った `U` と同じ。ADR-0052）。REDO は
    ///   途中では使えないことを案内するだけ。どちらも再実行の対象は変えない
    ///
    /// 入口の関係:
    /// - コマンドラインで打った名前 … `handle_submission` → `handle_text` → [`Self::start`]
    /// - リボン … ここ → [`Self::start`]（同じ先へ合流する）
    /// - パネルの「配置」 … [`Self::start_tool_directly`]（名前では作れない、対象の定義が
    ///   決まったツールを渡す）。こちらは何も実行していなくても `interrupt` する
    pub fn start_command_from_ui(&mut self, name: &str, doc: &mut Document) {
        self.try_start_from_ui(name, doc);
    }

    /// [`Self::start_command_from_ui`] の中身。断って何もしなかったときは `false`。
    fn try_start_from_ui(&mut self, name: &str, doc: &mut Document) -> bool {
        if self.is_composing() {
            self.cmdline
                .error("変換中です。確定するか Esc で取り消してから押してください");
            return false;
        }
        let immediate = tools::immediate(name);
        if immediate == Some(Immediate::Undo) && self.undo_window_start() {
            return true;
        }
        self.drop_window_start();
        if let Some(cmd @ (Immediate::Undo | Immediate::Redo)) = immediate {
            if self.text_entry().is_some() {
                // 図面は変わらないので、履歴に行を残さない。
                self.run_immediate(cmd, doc);
                return true;
            }
        }
        let busy = self.tool.is_some() || self.awaiting_selection;
        // 選択待ちの SELECTALL は中断せずに選び足す（Ctrl+A・打った名前と同じ。ADR-0044）。
        // 中断すると、ERASE を始めてから押したときに ERASE が消えてしまう。
        let selects_into_waiting =
            |c: &Immediate| *c == Immediate::SelectAll && self.awaiting_selection;
        if let Some(cmd) =
            immediate.filter(|c| busy && (c.keeps_running_command() || selects_into_waiting(c)))
        {
            self.cmdline.push_line(LineKind::Input, format!("> {name}"));
            self.run_immediate(cmd, doc);
            return true;
        }
        if self.refuse_unplaceable() {
            return false;
        }
        if busy {
            self.interrupt(doc);
        } else {
            self.cmdline.clear_input();
        }
        self.cmdline.push_line(LineKind::Input, format!("> {name}"));
        self.start(name, doc);
        true
    }

    /// リボンのメニューから、コマンドの始め方（円の「3 点」など）を選んだ。コマンド名を打ち、続けて
    /// `key` を打つ（空なら `Enter`）のと同じ。
    pub fn start_way_from_ui(&mut self, name: &str, key: &str, doc: &mut Document) {
        if self.try_start_from_ui(name, doc) && self.tool.is_some() {
            self.way = Some(key.to_owned());
            if !self.awaiting_selection {
                self.choose_way(doc);
            }
        }
    }

    /// メニューで選んだ始め方の字を打つ。
    fn choose_way(&mut self, doc: &mut Document) {
        let Some(key) = self.way.take().filter(|_| self.tool.is_some()) else {
            return;
        };
        if key.is_empty() {
            self.is_resting = true;
            self.handle_submission(Submission::Empty, doc);
            return;
        }
        self.handle_submission(Submission::Text(key), doc);
    }

    /// 選択肢の `Enter` をボタンで押してから、マウスが動いていないか。メニューは図面に重なるので、閉じた所に
    /// カーソルがあっても、指した所ではない。動いたら [`Self::stir`] を呼ぶこと。
    #[must_use]
    pub fn is_resting(&self) -> bool {
        self.is_resting
    }

    /// 選択肢を押した後に、マウスが動いた。
    pub fn stir(&mut self) {
        self.is_resting = false;
    }

    /// プロンプトの選択肢を押した（画面下のボタンと、`Shift`+右クリックのメニュー。ADR-0091）。
    /// **その字を打って `Enter` を押すのと同じ扱い**。
    ///
    /// 打ちかけの文字があれば、断って残す。選択肢を選んだ先の段階で使うつもりか、いまの段階の値の
    /// つもりかは分からないので、捨てることも、決めることもしない（ADR-0086 の決定 6）。変換中の文字も
    /// 読まない（ADR-0002）。
    pub fn press_choice(&mut self, act: &options::Act, doc: &mut Document) {
        if self.is_composing() {
            self.cmdline
                .error("変換中です。確定するか Esc で取り消してから押してください");
            return;
        }
        match act {
            // 打ちかけの文字があれば、右クリックと同じく、その文字で決まる。
            options::Act::Enter => {
                let typed = self.cmdline.is_half_typed();
                self.pressed_text = typed.then(|| self.cmdline.input().to_owned());
                self.is_resting = !typed;
                self.cmdline.press_enter();
            }
            options::Act::Key(_) if self.cmdline.is_half_typed() => {
                let text = self.cmdline.input();
                self.cmdline.error(format!(
                    "「{text}」が打ちかけです。Enter で決めるか、Esc で消してから選んでください"
                ));
            }
            options::Act::Key(key) => {
                self.cmdline.clear_input();
                self.cmdline.dismiss_error();
                self.handle_submission(Submission::Text(key.clone()), doc);
            }
        }
    }

    /// いまの段階の選択肢。何も実行していないか、文字を打っている間は空。
    #[must_use]
    pub fn choices(&self) -> Vec<options::Choice> {
        if self.tool.is_none() || self.text_entry().is_some() {
            return Vec::new();
        }
        let mut choices = options::choices(&self.prompt(), self.more_choices());
        if self.enter_needs_cursor() {
            choices.retain(|c| c.act != options::Act::Enter);
        }
        choices
    }

    /// 空の `Enter` が、図面の上のカーソルを要るか（[`Tool::enter_needs_cursor`]）。
    #[must_use]
    pub fn enter_needs_cursor(&self) -> bool {
        let tool = self
            .tool
            .as_deref()
            .filter(|_| !self.awaiting_selection && !self.aim.is_between());
        tool.is_some_and(|t| t.enter_needs_cursor())
    }

    /// プロンプトに書ききれない選択肢（`Tool::option_hints`）。
    #[must_use]
    pub fn more_choices(&self) -> &'static [(&'static str, &'static str)] {
        let tool = self.tool.as_deref().filter(|_| {
            // ツールの段階のプロンプトを出していない間。
            !self.awaiting_selection && !self.aim.is_between()
        });
        tool.map_or(&[], |t| t.option_hints())
    }

    /// 実行中のコマンドの名前（選択待ちを含む）。何も実行していなければ `None`。
    ///
    /// リボンが実行中のボタンを強調するのに使う。ツールの [`Tool::name`] はコマンド表の
    /// 正式名と一致している（`ribbon` のテストで検査している）。
    #[must_use]
    pub fn active_command(&self) -> Option<&'static str> {
        self.tool.as_ref().map(|t| t.name())
    }

    /// できあがったツールをそのまま起動する。
    ///
    /// パネルのボタンから、名前を打たせずにコマンドを始めるために使う。
    /// コマンドラインから起動したときと同じ経路（`begin_tool`）を通す。
    pub fn start_tool_directly(&mut self, tool: Box<dyn Tool>, doc: &mut Document) {
        if self.is_composing() {
            self.cmdline
                .error("変換中です。確定するか Esc で取り消してから押してください");
            return;
        }
        if self.refuse_unplaceable() {
            return;
        }
        self.interrupt(doc);
        self.begin_tool(tool, doc);
    }

    /// コマンド名からツールを起動する。
    fn start(&mut self, name: &str, doc: &mut Document) {
        let name = zoom_midway::as_command(name).unwrap_or(name);
        if let Some(cmd) = tools::immediate(name) {
            self.run_immediate(cmd, doc);
            // 一覧は、途中で見るだけのもの。空の `Enter` で繰り返すのは、その前のコマンド。
            if cmd != Immediate::Help {
                self.cmdline.remember_command(cmd.name());
            }
            return;
        }

        let Some(tool) = tools::create(name) else {
            let refusal = AimChoice::refusal_as_command(name);
            self.cmdline
                .error(refusal.unwrap_or_else(|| format!("不明なコマンドです: {name}")));
            return;
        };

        self.begin_tool(tool, doc);
    }

    /// ツールを実際に走らせる。`start` とパネルからの起動が共有する。
    fn begin_tool(&mut self, tool: Box<dyn Tool>, doc: &mut Document) {
        self.cmdline.dismiss_error();
        if tool.undoes_isolation() && self.can_restore_layers(doc) {
            self.restore_layers(doc);
            return;
        }
        if let Some(reason) = tool.refusal(&self.ctx(doc)) {
            self.cmdline.error(reason);
            return;
        }
        // LAYISO は、繰り返すと元に戻る。絞った直後の空の Enter で、絞りが解けないように。
        if tool.name() != layers::ISOLATE {
            self.cmdline.remember_command(tool.name());
        }
        // 開いたままだと、作図領域のクリックが履歴に吸われる。
        self.cmdline.close_full_history();
        let wants_selection = tool.wants_selection();
        if tool.region_asked().is_some() {
            self.enclosed.forget_marks();
        }
        self.steps.clear();
        self.discarded.clear();
        self.foretold = None;
        self.tool = Some(tool);

        if wants_selection && self.selection.is_empty() {
            // 選択をやり直すので、前のコマンドが使った範囲も捨てる。
            self.forget_windows();
            self.awaiting_selection = true;
        } else if wants_selection {
            // 既に選択済みならそのまま先へ進む。
            self.feed_tool(StepInput::SelectionReady, doc);
            // 始める前に済んでいた選択は、このコマンドの手ではない。ここから戻るとコマンドが終わる。
            self.steps.clear();
        } else if let Some(input) = self
            .tool
            .as_ref()
            .and_then(|tool| tool.step_from_selection(&self.ctx(doc)))
        {
            let before = doc.revision();
            self.feed_tool(input, doc);
            // 選んだだけの手には戻らない。図面を変えたなら（HATCH）、そのひとつは取り消せるように残す。
            if doc.revision() == before {
                self.steps.clear();
            }
        }
        self.foretell_unseen(doc);
    }

    fn run_immediate(&mut self, cmd: Immediate, doc: &mut Document) {
        // 図面の変更ではないものは UI 要求として外へ渡す。
        match cmd {
            Immediate::LayerPanel => {
                self.ui_actions.push(UiAction::ToggleLayerPanel);
                return;
            }
            Immediate::ShowAllLayers => {
                self.show_all_layers(doc);
                return;
            }
            Immediate::ComponentPanel => {
                self.ui_actions.push(UiAction::ToggleComponentPanel);
                return;
            }
            Immediate::PropertiesPanel => {
                self.ui_actions.push(UiAction::TogglePropertiesPanel);
                return;
            }
            Immediate::Help => {
                self.ui_actions.push(UiAction::OpenHelp);
                return;
            }
            Immediate::SelectAll => {
                self.select_all(doc);
                return;
            }
            Immediate::CopyClip => {
                self.copy_selection(None, doc);
                return;
            }
            Immediate::CutClip => {
                self.cut_selection(doc);
                return;
            }
            Immediate::PasteClip => {
                self.request_paste(Place::Cursor);
                return;
            }
            Immediate::PasteOriginal => {
                self.request_paste(Place::Original);
                return;
            }
            Immediate::EndComponentEdit => {
                self.end_component_edit(doc);
                return;
            }
            Immediate::File(action) => {
                self.ui_actions.push(UiAction::File(action));
                return;
            }
            // 打っている文字があれば、1 手戻ると全部消える。入力欄の中の取り消しにする。
            Immediate::Undo | Immediate::Redo if self.text_entry().is_some() => {
                self.undo_in_field = Some(cmd);
                return;
            }
            // コマンドの途中の UNDO は、図面ではなくそのコマンドの手を 1 つ戻す（ADR-0052）。
            // REDO は使えない（戻した手はツールの状態ごと捨てているので、やり直せない）。
            Immediate::Undo if self.tool.is_some() => {
                self.step_back(doc);
                if self.tool.is_none() {
                    // Ctrl+Z を押し続けていても、コマンドが終わったところで一度止める。
                    // 気づかないうちに、始める前の図形まで取り消さないように。
                    self.cmdline.stop_key_repeat();
                }
                return;
            }
            Immediate::Redo if self.tool.is_some() => {
                self.info_once(steps::REDO_UNAVAILABLE);
                return;
            }
            Immediate::Undo if self.can_restore_discarded(doc) => {
                self.restore_discarded(doc);
                return;
            }
            Immediate::Undo | Immediate::Redo => {}
        }

        let groups = selection::whole_groups_of(doc, &self.selection);
        let crossed = selection::groups_of(doc, &self.crossed);
        let mut is_across_edit = false;
        let layers = doc.layers();
        let current = layers.get(layers.current()).filter(|l| l.visible);
        let shown = current.map(|_| layers.current());
        let before = unseen::Before::new(doc, []);
        let result = match cmd {
            Immediate::Undo => doc.undo(),
            Immediate::Redo => doc.redo(),
            _ => unreachable!("直前に処理済み"),
        };
        match result {
            Ok(Some(name)) => {
                self.cmdline
                    .info(format!("{}: {}", cmd.name(), display_name(name)));
                is_across_edit = matches!(name, editing::ENTER_COMMAND | editing::EXIT_COMMAND);
                if is_across_edit {
                    self.follow_edit_history(cmd);
                }
                self.follow_layers(cmd, name, shown, doc);
                self.tell_unseen(before.newly_framed(doc));
            }
            // キーを押し続けると毎回ここへ来るので、同じ行を重ねない。
            Ok(None) => self.info_once(match cmd {
                Immediate::Undo => "これ以上取り消せません",
                _ => "やり直せる操作がありません",
            }),
            Err(e) => self.cmdline.error(format!("{}: {e}", cmd.name())),
        }
        self.selection.retain_editable(doc);
        // 編集の境目では、選択は空のままにする（ADR-0079）。
        if !is_across_edit {
            self.select_members(&groups, &crossed, doc);
        }
    }

    /// `groups` の、選べる一員を全部選ぶ。分解やその取り消しで一員が入れ替わっても、まとまりが欠けない。
    ///
    /// `crossed` は、図面が変わる前に交差窓で選んであったグループ。入れ替わった一員も、同じ窓で選んだことに
    /// する。個別に選んだものにすると、続く STRETCH で、窓の外にあった矢印まで動く。
    fn select_members(
        &mut self,
        groups: &BTreeSet<GroupId>,
        crossed: &BTreeSet<GroupId>,
        doc: &Document,
    ) {
        for id in selection::members_of(doc, groups) {
            self.select_whole(id);
        }
        for id in selection::members_of(doc, &(groups & crossed)) {
            self.crossed.insert(id);
        }
    }

    /// コンポーネントの編集の出入りを取り消した・やり直した後に、編集中かどうかも合わせる。
    ///
    /// Ctrl+Z を押し続けていても、編集の境目で一度止める（コマンドの始まりと同じ理由）。
    fn follow_edit_history(&mut self, cmd: Immediate) {
        let undone = matches!(cmd, Immediate::Undo);
        // やり直しで置かれる要素の ID は初回と同じ（ADR-0051）なので、控えた編集がそのまま使える。
        self.editing = if undone {
            self.edit_history.undo()
        } else {
            self.edit_history.redo()
        };
        self.cmdline.info(match (&self.editing, undone) {
            (Some(_), _) => EDITING_NOTE,
            (None, true) => "コンポーネントの編集を始める前に戻りました",
            (None, false) => EDIT_ENDED,
        });
        self.leave_selection();
        self.cmdline.stop_key_repeat();
    }

    /// ツールへ 1 手渡し、結果を処理する。
    ///
    /// ツールが続く手は、渡す前の状態の控えを積む（「1 手戻る」。ADR-0052）。断られた手
    /// （`Reject`）は状態が変わらないので積まない。
    ///
    /// 点は、次の 1 点の決め方（[`aim`]）を通してから渡す。クリックも座標もここを通る。
    fn feed_tool(&mut self, mut input: StepInput, doc: &mut Document) {
        if let StepInput::Point(p) = &mut input {
            match self.aim.take_point(*p) {
                Some(aimed) => *p = aimed,
                None => {
                    self.cmdline.dismiss_error();
                    return;
                }
            }
        }
        // 点が決まったら、寸法入力の固定と、次の 1 点の決め方を外す（次の点へ進んだ）。
        // 断られたら外さない（同じ固定のまま打ち直せるように）。
        // オプションの言葉や、その値（RECTANGLE の角丸の半径など）では、聞かれている点はまだ決まらない。
        // 値だけの欄（OFFSET の距離）では、値が点の代わりになる。
        let settles = match input {
            StepInput::Point(_) => true,
            StepInput::Number(_) => self.tool.as_ref().is_some_and(|t| t.takes_distance()),
            // 絞ったスナップの点で、図形の上の所を決めた（BREAK）。
            StepInput::Entity { .. } => self.snap_once().is_some(),
            _ => false,
        };
        if matches!(input, StepInput::SelectionReady) {
            self.remember_selection();
        }
        let is_enter = matches!(input, StepInput::Enter);
        let is_picked = matches!(input, StepInput::SelectionReady)
            && self.tool.as_ref().is_some_and(|t| t.wants_selection());
        let was_raw = self.wants_raw_text();
        // 塗る所・測る所の中を指したクリックと、見る範囲の角は、図形の点を決めたのではない。
        let frames = self.tool.as_ref().is_some_and(|t| t.frames_view());
        let place = match input {
            StepInput::Point(p) if !self.aims_at_region() && !frames => Some(p),
            _ => None,
        };
        self.advance(settles, is_enter, |tool, ctx| tool.step(input, ctx), doc);
        if place.is_some() && !self.cmdline.is_refused() {
            self.latest_point = place;
        }
        if is_picked && self.is_too_large {
            // 選んだだけで決まるコマンド（EXPLODE など）。打ち直す値が無いので、続けても同じ理由で断られる。
            self.end_tool();
        }
        let first = self.tool.as_ref().and_then(|t| t.first_text());
        if let Some(text) = first.filter(|_| !was_raw) {
            self.cmdline.offer_text(text);
        }
    }

    /// ツールを 1 手進めて、結果を処理する（[`Self::feed_tool`] の本体）。
    ///
    /// `settles` … 聞かれている点が決まる手か。`is_enter` … 空の `Enter` か。
    fn advance(
        &mut self,
        settles: bool,
        is_enter: bool,
        step: impl FnOnce(&mut dyn Tool, &ToolCtx<'_>) -> StepOutcome,
        doc: &mut Document,
    ) {
        let Some(before) = self.checkpoint(doc) else {
            return;
        };
        let Some(mut tool) = self.tool.take() else {
            return;
        };
        // クリックは確定操作（`CommandLine::finish_frame`）を通らないので、前の断りはここで下げる。
        self.cmdline.dismiss_error();
        // 選択待ちで届くのは `SelectionReady`（[`Self::finish_selection`]）だけ。ここで選択待ちが終わる。
        let was_selecting = std::mem::take(&mut self.awaiting_selection);
        let was_typing = before.is_typing();
        let kept = tool.clone_box();
        self.is_too_large = false;

        let mut ctx = self.ctx(doc);
        if is_enter && self.is_resting {
            ctx.cursor = None;
        }
        let outcome = step(tool.as_mut(), &ctx);

        let name = tool.name();
        if settles && !matches!(outcome, StepOutcome::Reject(_)) {
            self.cmdline.reset_dimension();
            self.aim = aim::Aim::default();
        }
        match outcome {
            StepOutcome::Continue => {
                if was_typing && tool.text_entry().is_none() {
                    // 何も打たずに入力欄を閉じた。開く前に戻っただけなので、手には数えない。
                    self.take_opening();
                } else {
                    self.record_step(before, false, doc);
                }
                self.tool = Some(tool);
                self.foretell_unseen(doc);
            }
            StepOutcome::Answer(text) => {
                self.cmdline.push_line(LineKind::Answer, text);
                self.record_step(before, false, doc);
                self.tool = Some(tool);
            }
            StepOutcome::AnswerAndFinish(text) => self.cmdline.push_line(LineKind::Answer, text),
            StepOutcome::ContinueAndTell(note) => {
                self.cmdline.info(note);
                self.record_step(before, false, doc);
                self.tool = Some(tool);
            }
            StepOutcome::Reject(msg) => {
                self.cmdline.error(msg);
                // 選択を確定したのに断られた（UNGROUP でグループに属さない図形を選んだ等）。選択待ちは
                // もう終わっているので 1 手に数え、戻って選び直せるようにする。
                if was_selecting {
                    self.record_step(before, false, doc);
                }
                self.tool = Some(tool);
            }
            StepOutcome::Apply(cmd) => {
                let groups = selection::groups_of(doc, &self.selection);
                let crossed = selection::groups_of(doc, &self.crossed);
                let applied = self.apply_and_tell(cmd, name, None, doc);
                if applied {
                    let drawn = doc.entities().iter().last().map(|(id, _)| id);
                    self.drawn_from.extend(drawn.zip(tool.drawn_from()));
                }
                let note = tool.note_for_groups().filter(|_| applied);
                if let Some(note) = note.filter(|_| !groups.is_empty()) {
                    self.select_members(&groups, &crossed, doc);
                    self.cmdline.info(note);
                }
            }
            StepOutcome::ApplyAndTell(cmd, note) => {
                self.apply_and_tell(cmd, name, Some(note), doc);
            }
            StepOutcome::ApplyRememberAndFinish(cmd, settings, note) => {
                if self.apply_and_tell(cmd, name, Some(note), doc) {
                    self.settings = settings;
                }
            }
            StepOutcome::ApplyAndContinue(cmd) => {
                self.apply_and_continue(cmd, tool, before, doc);
            }
            StepOutcome::ApplyAndWarn(cmd, note) => {
                if self.apply_and_tell(cmd, name, None, doc) {
                    self.cmdline.warn_near_cursor(note);
                }
            }
            StepOutcome::ApplyContinueAndWarn(cmd, note) => {
                if self.apply_and_continue(cmd, tool, before, doc) {
                    self.cmdline.warn_near_cursor(note);
                }
            }
            StepOutcome::ApplyContinueAndTell(cmd, note) => {
                if self.apply_and_continue(cmd, tool, before, doc) {
                    self.cmdline.info(note);
                }
            }
            StepOutcome::ApplyAndRemember(cmd, settings) => {
                let typed_height = before.typed_height();
                if self.apply_and_continue(cmd, tool, before, doc) {
                    self.settings = settings;
                    // 自動で決めた高さは、文字を置いたときだけ次へ引き継ぐ。
                    if was_typing && settings.text.height.is_none() {
                        self.auto_text_height = typed_height;
                    }
                }
            }
            StepOutcome::ApplyRememberAndLeave {
                command,
                settings,
                left,
                note,
            } => {
                if self.apply_and_continue(command, tool, before, doc) {
                    self.settings = settings;
                    if !left.is_empty() {
                        self.selection.clear();
                        self.forget_windows();
                        self.selection.extend(left);
                    }
                    self.cmdline.warn_near_cursor(note);
                }
            }
            StepOutcome::ApplyAndSelect(cmd, note) => self.apply_and_select(cmd, name, note, doc),
            StepOutcome::Copy { base } => self.copy_selection(Some(base), doc),
            StepOutcome::Done(note) => self.cmdline.info(note),
            StepOutcome::Select(ids, note) => {
                for id in ids {
                    self.select_whole(id);
                }
                self.cmdline.info(note);
            }
            StepOutcome::View(action) => {
                self.view_actions.push(action);
            }
            StepOutcome::Setting(settings) => {
                // 覚えた値（FILLET の半径など）は戻さない。戻るのは入力の段階だけ。
                self.settings = settings;
                self.record_step(before, false, doc);
                self.tool = Some(tool);
            }
            StepOutcome::SwitchLayers {
                command,
                note,
                stays,
            } => {
                let applied = if stays {
                    self.apply_and_continue(command, tool, before, doc)
                } else {
                    self.apply(command, name, doc)
                };
                if applied {
                    self.selection.retain_editable(doc);
                    self.cmdline.info(note);
                }
            }
            StepOutcome::IsolateLayers(layers) => {
                self.isolate_layers(&layers, doc);
                // 指したロック中の図形を、選んだままにしない。
                self.selection.retain_editable(doc);
            }
            StepOutcome::MakeCurrentLayer(layer) => self.make_current(layer, doc),
            StepOutcome::EditComponent(instance) => {
                let shown = unseen::Before::new(doc, [instance]);
                match EditSession::enter(doc, instance) {
                    Ok(mut session) => {
                        session.follows = self.settings.dimensions_follow;
                        self.leave_selection();
                        let before = self.editing.replace(session.clone());
                        self.edit_history.push(before, Some(session));
                        self.cmdline.info(EDITING_NOTE);
                        self.tell_unseen(shown.note(doc));
                    }
                    Err(e) => self.cmdline.error(format!("{}: {e}", display_name(name))),
                }
            }
            StepOutcome::Abort(msg) => self.cmdline.error(format!("{}: {msg}", display_name(name))),
            StepOutcome::Finish if is_enter => self.finish_by_enter(before),
            StepOutcome::Finish => {}
        }
        if self.is_too_large {
            // 値を打ち直せるように、決める前の段階へ戻す。
            self.tool = Some(kept);
        }
        if self.tool.is_none() {
            self.end_tool();
            self.resume(doc);
        }
        if !was_typing && self.text_entry().is_some() {
            self.entries_opened += 1;
        }
    }

    /// 図面へ適用し、`tool` のまま続ける。適用できたかを返す。`before` … この手の前の控え。
    ///
    /// 打った文字を置く手は、断られたら入力欄へ戻す（打った文字を失わない）。
    fn apply_and_continue(
        &mut self,
        cmd: Box<dyn cad_core::Command>,
        mut tool: Box<dyn Tool>,
        before: steps::Step,
        doc: &mut Document,
    ) -> bool {
        let shown = unseen::Before::new(doc, []);
        let scale = |doc: &Document| doc.settings().dim_style.map(|s| s.scale);
        let scale_before = scale(doc);
        let applied = self.apply(cmd, tool.name_now(self.shift), doc);
        if applied {
            tool.placed(&shown.created(doc));
            if tool.uses_hatch_pattern() {
                self.hatch.keep_spacing(self.px_len);
            }
            if tool.region_asked().is_some() {
                self.enclosed.keep_near_misses(doc.revision());
            }
            if let Some(new) = scale(doc).filter(|_| scale(doc) != scale_before) {
                let how = if scale_before.is_none() {
                    "（S で変更）"
                } else {
                    ""
                };
                let text = tools::dimension::scale_text(new);
                self.cmdline.info(format!("寸法の大きさ: {text}{how}"));
            }
            if before.is_typing() {
                self.record_typed(before, doc);
            } else {
                self.record_step(before, true, doc);
            }
            self.tell_unseen(shown.note(doc));
        } else if before.is_typing() {
            tool = before.into_tool();
        } else if !self.is_too_large {
            self.record_refused_step(before, tool.as_ref(), doc);
        }
        self.tool = Some(tool);
        applied
    }

    /// 図面へ適用し、できたら `note` を知らせる。結果に見えないものがあれば、それも言う。できたかを返す。
    fn apply_and_tell(
        &mut self,
        cmd: Box<dyn cad_core::Command>,
        name: &'static str,
        note: Option<String>,
        doc: &mut Document,
    ) -> bool {
        let shown = unseen::Before::new(doc, self.selection.to_vec());
        let applied = self.apply(cmd, name, doc);
        if applied {
            if let Some(note) = note {
                self.cmdline.info(note);
            }
            // 前もって言ったことは、置いた後の案内が引き継ぐ。同じことを 2 行にしない。
            if let Some(foretold) = self.foretold.take() {
                self.cmdline.retract_warning(&foretold);
            }
            self.tell_unseen(shown.note(doc));
        }
        applied
    }

    /// 置き場所を聞いているコンポーネントが、置いても見えないものなら、決めさせる前に言う（Issue #142）。
    /// 仮の形が出ないので、黙っていると、何を置こうとしているのか分からない。
    fn foretell_unseen(&mut self, doc: &Document) {
        let placing = self.tool.as_ref().and_then(|tool| tool.about_to_place());
        let Some(def) = placing else {
            return;
        };
        self.foretold = unseen::before_placing(doc, def);
        self.tell_unseen(self.foretold.clone());
    }

    /// 結果が見えないことを、警告の色で言う。続けて何個も置くと同じ文になるので、前に出した行は消す。
    fn tell_unseen(&mut self, note: Option<String>) {
        if let Some(note) = note {
            self.cmdline.warn_moving_down(note);
        }
    }

    /// 図形に付いてきた・こなかった寸法のことを言う。
    fn tell_dimensions(&mut self, notes: dimension_notes::Notes) {
        if let Some(text) = notes.changed {
            self.cmdline.info(text);
        }
        if let Some(text) = notes.left {
            self.cmdline.warn_moving_down(text);
        }
    }

    /// 図面へ適用し、できたかを返す。できなければエラーを出す。
    fn apply(
        &mut self,
        cmd: Box<dyn cad_core::Command>,
        name: &'static str,
        doc: &mut Document,
    ) -> bool {
        let follows = self.settings.dimensions_follow;
        let applied = match dimension_notes::apply(doc, cmd, follows) {
            Ok(notes) => {
                self.tell_dimensions(notes);
                true
            }
            Err(cad_core::CadError::TooLarge) => {
                self.is_too_large = true;
                self.cmdline.error(TOO_LARGE);
                false
            }
            Err(e) => {
                // 「TRIM: 編集できません: …」と前置きを重ねない。
                let why = match e {
                    cad_core::CadError::NotEditable(_) => crate::tools::offset::reason(&e),
                    e => e.to_string(),
                };
                self.cmdline.error(format!("{}: {why}", display_name(name)));
                false
            }
        };
        self.selection.retain_existing(doc);
        applied
    }

    // ---- キャンバスからの入力 ---------------------------------------------

    /// 吸い付く前のカーソル位置。作図領域の外なら `None`。
    #[must_use]
    pub fn unsnapped(&self) -> Option<Point2> {
        self.unsnapped
    }

    /// 吸い付く前のカーソル位置を伝える。作図領域の外なら `None`。毎フレームとクリックのたびに、
    /// [`Self::click_target`] より先に呼ぶ。
    ///
    /// 図形はこの位置で選ぶ。角や T 字に吸い付いた点では、集まる線がどれも同じ近さになり、描いた順で
    /// 決まってしまう。
    pub fn set_unsnapped(&mut self, unsnapped: Option<Point2>) {
        self.unsnapped = unsnapped;
        // 値を打っている間に基点が替わると、打った値が捨てられる。
        let is_typing = self.cmdline.has_input()
            || self.is_composing()
            || self.cmdline.dimension_locks().is_some();
        let is_free = !is_typing && !self.is_resting && self.aim.first().is_none();
        if let (Some(tool), Some(cursor), true) = (self.tool.as_mut(), unsnapped, is_free) {
            tool.follow(cursor);
        }
    }

    /// いまキャンバスをクリックしたら何として扱われるか。
    #[must_use]
    pub fn pick_stage(&self) -> PickStage {
        let tool = self.tool.as_deref();
        let locked = tool.map_or(LockedShapes::Skip, |t| t.locked_shapes());
        if !self.wants_point() {
            PickStage::Select(locked)
        } else if self.wants_entity() {
            PickStage::Entity(locked)
        } else {
            PickStage::Point
        }
    }

    /// `model` をクリックしたら何が起きるか。図面も状態も変えない。
    ///
    /// [`Self::handle_click`] とホバーの強調（`hover::Hover`）の両方がここを通る。
    /// `pick_tolerance` はモデル空間での拾い半径。
    ///
    /// 待機中は、選択した図形のグリップ（[`Self::grips`]）を図形より先に見る（Issue #30）。
    /// `shift` が押されていればグリップは見ない（Shift + クリックは選択から外す操作なので）。
    /// グリップの当たりは、グリップを中心とする一辺 `2 × pick_tolerance` の正方形（画面上で一定）。
    pub fn click_target(
        &self,
        model: Point2,
        pick_tolerance: f64,
        shift: bool,
        doc: &Document,
        picker: &mut dyn Picker,
    ) -> ClickTarget {
        if !shift && self.grips_enabled(doc) {
            let shown = self.grips(doc, pick_tolerance);
            if let Some(g) = grips::hit(&shown, model, pick_tolerance) {
                let group = g.whole_group().and_then(|id| doc.groups().get(id));
                let name = group.map(|group| group.name.clone());
                return ClickTarget::Grip(g.named(name));
            }
        }
        let mut pick = |locked| match locked {
            LockedShapes::Skip => picker.pick(doc, model, pick_tolerance),
            LockedShapes::Only => picker.pick_locked(doc, model, pick_tolerance),
            LockedShapes::Also => {
                let free = picker.pick(doc, model, pick_tolerance);
                free.or_else(|| picker.pick_locked(doc, model, pick_tolerance))
            }
        };
        match self.pick_stage() {
            // 拾えなかったクリックは点のまま渡し、ツール側で案内させる（ADR-0024）。
            PickStage::Entity(locked) => match pick(locked) {
                Some(id) => ClickTarget::Entity { id, at: model },
                None => ClickTarget::Point(model),
            },
            PickStage::Point => match self.shape_under(model, pick_tolerance, doc, picker) {
                Some((id, at)) => ClickTarget::Entity { id, at },
                None => ClickTarget::Point(model),
            },
            // グループの一員を選んだらグループ全体を対象にする（AutoCAD の既定）。
            // ロック・非表示のレイヤにある一員は入らない（Issue #51）。
            PickStage::Select(locked) => match pick(locked) {
                // ロックした図形は、グループにかかわらず、それだけ。
                Some(id) if !selection::is_editable(doc, id) => ClickTarget::Select(vec![id]),
                Some(id) => ClickTarget::Select(selection::expand_to_group(doc, id)),
                None => ClickTarget::Nothing,
            },
        }
    }

    /// 点か図形のどちらでもよい段階（[`Tool::takes_shapes`]）か。
    #[must_use]
    pub fn takes_shapes(&self) -> bool {
        // 次の点の決め方を選んでいる間は、点を指すつもりでいる。ただし、どの図形かも要る段階なら、
        // スナップの種類を絞っただけでは、図形を指すのをやめない。
        let needs_shape = self.tool.as_deref().is_some_and(Tool::needs_shape);
        let aims = self.aim.is_between() || (self.snap_once().is_some() && !needs_shape);
        let of_tool = |t: &dyn Tool| t.takes_shapes(self.typed_value());
        (self.wants_snap() || self.aims_at_region())
            && !aims
            && self.tool.as_deref().is_some_and(of_tool)
    }

    /// 点を待っている段階で、図形として使うクリックなら、その図形と、指した位置（吸い付く前）。
    fn shape_under(
        &self,
        model: Point2,
        pick_tolerance: f64,
        doc: &Document,
        picker: &mut dyn Picker,
    ) -> Option<(EntityId, Point2)> {
        if self.is_on_grid {
            return None;
        }
        let tool = self.tool.as_deref().filter(|_| self.takes_shapes())?;
        if self.snapped.is_some_and(|kind| !tool.prefers_shape(kind)) {
            return None;
        }
        let at = self.unsnapped.unwrap_or(model);
        // 吸い付く距離は拾う距離より長い。吸い付いた図形には届かせる。
        let reach = if self.snapped.is_some() {
            pick_tolerance.max(at.dist(model) + len_tolerance(at.x, at.y))
        } else {
            pick_tolerance
        };
        let ctx = self.ctx(doc);
        let usable = |entity: &Entity| tool.takes_shape(entity, at, &ctx);
        let free = picker.pick_usable(doc, at, reach, &usable);
        let picked = free.or_else(|| {
            let is_wanted = tool.locked_shapes() == LockedShapes::Also;
            is_wanted.then(|| picker.pick_usable_locked(doc, at, reach, &usable))?
        });
        picked.map(|id| (id, at))
    }

    /// `target`（[`Self::click_target`] の結果）をクリックしたら図面がどう変わるか
    /// （TRIM / EXTEND の結果プレビュー、Issue #34 段階 2）。図面も状態も変えない。
    ///
    /// 図形を指す段階で拾えた図形（[`ClickTarget::Entity`]）だけを、実行中のツールの
    /// [`Tool::entity_preview`] へ渡す。クリック（[`Self::handle_click`]）がツールへ渡す
    /// `StepInput::Entity { id, at }` と同じ値なので、プレビューとクリックの結果は一致する。
    /// どのツールが対応するかはツールが決める（コマンド名で分岐しない）。
    /// `boundaries` は境界の列のキャッシュ（`hover::Hover` が持つ）。
    ///
    /// # Errors
    ///
    /// クリックしても断られる理由。見え方と同じ 1 回の計算から出す。
    pub fn entity_preview(
        &self,
        target: &ClickTarget,
        doc: &Document,
        boundaries: &mut Boundaries,
    ) -> Result<Option<EntityPreview>, String> {
        let is_region = matches!(target, ClickTarget::Point(_)) && self.aims_at_region();
        if is_region || matches!(target, ClickTarget::Entity { .. }) {
            if let Some(why) = self.typed_refusal() {
                return Err(why);
            }
        }
        let (ClickTarget::Entity { id, at }, Some(tool)) = (target, &self.tool) else {
            return Ok(None);
        };
        let mut ctx = PreviewCtx::new(self.ctx(doc), boundaries);
        let shown = tool.entity_preview(*id, *at, &mut ctx)?;
        if let Some(change) = &shown {
            check_range(change.added.iter().chain(&change.made), doc)?;
        }
        Ok(shown)
    }

    /// いまなぞり終えたら図面がどう変わるか。`picked` は、横切った図形と、それぞれの横切った所。
    pub fn trace_preview(
        &self,
        picked: &[Picked],
        doc: &Document,
        boundaries: &mut Boundaries,
    ) -> Option<EntityPreview> {
        if self.typed_refusal().is_some() {
            return None;
        }
        let mut ctx = PreviewCtx::new(self.ctx(doc), boundaries);
        self.tool.as_ref()?.trace_preview(picked, &mut ctx)
    }

    /// 左ドラッグを、なぞって指す操作として受け取るか（[`Tool::wants_trace`]）。
    #[must_use]
    pub fn wants_trace(&self) -> bool {
        matches!(self.pick_stage(), PickStage::Entity(_))
            && self.tool.as_ref().is_some_and(|t| t.wants_trace())
    }

    /// 実行中のツールが、左ドラッグを、囲んだ図形の指定として受け取るか。
    #[must_use]
    pub fn wants_window(&self) -> bool {
        matches!(self.pick_stage(), PickStage::Entity(_))
            && self.tool.as_ref().is_some_and(|t| t.wants_window())
    }

    /// なぞり終えた。`picked` は、横切った図形と、それぞれの横切った所。
    pub fn handle_trace(&mut self, picked: Vec<Picked>, shift: bool, doc: &mut Document) {
        self.shift = shift;
        self.cmdline.drop_blank_input();
        if let Some(why) = self.typed_refusal() {
            self.cmdline.error(why);
            return;
        }
        self.advance(false, false, |tool, ctx| tool.trace(picked, ctx), doc);
    }

    /// キャンバスがクリックされた。
    ///
    /// `pick_tolerance` はモデル空間での拾い半径。何が起きるかは [`Self::click_target`] が決める。
    pub fn handle_click(
        &mut self,
        model: Point2,
        shift: bool,
        pick_tolerance: f64,
        doc: &mut Document,
        picker: &mut dyn Picker,
    ) {
        self.forget_stale_windows();
        self.shift = shift;
        self.cmdline.drop_blank_input();
        if self.take_corner(model, model, shift, pick_tolerance, doc, picker) {
            return;
        }
        match self.click_target(model, pick_tolerance, shift, doc, picker) {
            ClickTarget::Grip(g) => self.start_grip(&g, doc),
            ClickTarget::Point(p) if self.wants_window() && !self.cmdline.has_input() => {
                self.nothing_clicked(p, shift, doc);
            }
            ClickTarget::Point(p) => self.point_clicked(p, doc),
            ClickTarget::Entity { id, at } => {
                if let Some(why) = self.typed_refusal() {
                    self.cmdline.error(why);
                } else if self.cmdline.has_input() && self.click_confirms_typed() {
                    self.settle_typed(at, doc);
                } else {
                    self.feed_tool(StepInput::Entity { id, at }, doc);
                }
            }
            ClickTarget::Nothing => self.nothing_clicked(model, shift, doc),
            ClickTarget::Select(members) => {
                let before = self.checkpoint(doc);
                for member in members {
                    if shift {
                        self.selection.remove(member);
                    } else {
                        self.select_whole(member);
                    }
                }
                self.forget_stale_windows();
                self.record_selecting(before, false, doc);
            }
        }
    }

    /// 点を待っている段階のクリック。打ちかけの文字があれば、見えている仮の形のとおり、その値で確定する
    /// （[`Self::settle_typed`]）。
    fn point_clicked(&mut self, p: Point2, doc: &mut Document) {
        if self.text_entry().is_some() {
            self.clicked_outside_entry(p, doc);
            return;
        }
        // 変換中の文字は読まない（ADR-0002）。値で決める段階のほかは、クリックした位置をそのまま使う。
        let is_read = !self.cmdline.is_composing() || self.click_confirms_typed();
        if self.cmdline.has_input() && is_read && self.settles_typed() {
            self.settle_typed(p, doc);
            return;
        }
        // `Tab` で固定した距離。入力欄は空になっている。
        let locked = self.typed_value().filter(|_| {
            self.takes_distance() && !self.cmdline.has_input() && self.click_confirms_typed()
        });
        if let Some(distance) = locked {
            self.feed_tool(StepInput::Number(distance), doc);
            return;
        }
        // 2 点の中点の 1 つ目は、まだツールへ渡る点ではない。
        let refusal = self.tool.as_ref().and_then(|t| {
            let is_first = self.aim.is_between() && self.aim.first().is_none();
            (!is_first).then(|| t.click_refusal(self.aimed(p), &self.ctx(doc)))?
        });
        if let Some(why) = refusal {
            self.cmdline.error(why);
            return;
        }
        self.feed_tool(StepInput::Point(p), doc);
    }

    /// 打ちかけの文字があるときのクリック。`p` は、打ちかけの長さや幅に従わせた後の点（[`Self::constrain`]）。
    ///
    /// - 寸法入力の数値 … `p` に決める（`Enter` と同じ点）
    /// - 値を聞く段階（[`Self::click_confirms_typed`]）… その値に決める
    /// - ほか（座標・途中の式など）… 断る。座標の点は仮の形に見えていないので、クリックでは決めない
    fn settle_typed(&mut self, p: Point2, doc: &mut Document) {
        if self.cmdline.is_composing() {
            self.cmdline
                .error("変換中です。確定するか Esc で取り消してからクリックしてください");
            return;
        }
        let text = self.cmdline.input().to_owned();
        let is_number = matches!(dimension::classify(&text), dimension::BufferKind::Number(_));
        if let Some(values) = self.dimension_values().filter(|_| is_number) {
            let described = self.dimension_kind().describe(values);
            self.cmdline
                .push_line(LineKind::Input, format!("> {described}"));
            self.cmdline.use_dimension_input();
            self.feed_tool(StepInput::Point(p), doc);
            return;
        }
        if !self.click_confirms_typed() || coord::looks_like_point(&text) {
            self.cmdline.error(self.why_typed_blocks());
            return;
        }
        let number = self.cmdline.typed_number();
        let text = self.cmdline.take_input();
        self.cmdline.push_line(LineKind::Input, format!("> {text}"));
        let Some(number) = number else {
            self.handle_text(&text, doc);
            return;
        };
        self.settle_sum(&text, None);
        self.feed_tool(StepInput::Number(number), doc);
    }

    /// 選択が空なら、交差窓の記録も捨てる（Issue #139）。
    ///
    /// 記録は「いまの選択を、どの窓で選んだか」。選択が空になっても残すと、次に選んだ図形に前の窓が
    /// 当てはめられ、STRETCH が何も動かさない。選択は図形の削除や取り消しでも空になるので、選ぶ操作の
    /// 前と後の両方で呼ぶ。
    fn forget_stale_windows(&mut self) {
        if self.selection.is_empty() {
            self.forget_windows();
        }
    }

    /// 選択に使った交差窓の記録を捨てる。
    fn forget_windows(&mut self) {
        self.crossing_rects.clear();
        self.crossed.clear();
    }

    /// 図形を個別に（交差窓でなく）選択へ足す。
    fn select_whole(&mut self, id: EntityId) {
        if !self.selection.contains(id) {
            self.selection.insert(id);
            // 前に交差窓で選び、外してから選び直したものは、個別に選んだものになる。
            self.crossed.remove(id);
        }
    }

    /// `ids` それぞれに [`Self::select_whole`] をするのと同じ。
    fn select_all_whole(&mut self, mut ids: Vec<EntityId>) {
        ids.retain(|id| !self.selection.contains(*id));
        if !self.crossed.is_empty() {
            ids.iter().for_each(|id| self.crossed.remove(*id));
        }
        self.selection.extend(ids);
    }

    /// `model` を右クリックしてメニューを出す前に、選択を合わせる（ADR-0052）。
    ///
    /// 図形の上で、それが選択に入っていなければ、選択をその図形（グループならグループ全体）に
    /// **替える**。メニューの「消す」「移動」が、指した図形だけに効くように。選択に入っている
    /// 図形の上と、何も無い所では選択を変えない。
    ///
    /// ロックした図形は選べない。何も選んでいないときだけ、そのレイヤをレイヤの操作の対象にする
    /// （ADR-0071）。選んであるものは残す。線の多い下図の上では、どこで右クリックしても下図に当たる。
    pub fn select_for_menu(
        &mut self,
        model: Point2,
        pick_tolerance: f64,
        doc: &Document,
        picker: &mut dyn Picker,
    ) {
        self.menu_layer = None;
        self.menu_away = false;
        self.menu_path = shape_menu::PointedPath::find(self, model, pick_tolerance, doc, picker);
        let Some(id) = picker.pick(doc, model, pick_tolerance) else {
            self.menu_away = !self.selection.is_empty();
            if self.selection.is_empty() {
                let locked = picker.pick_locked(doc, model, pick_tolerance);
                let entity = locked.and_then(|id| doc.entities().get(id));
                self.menu_layer = entity.map(|entity| entity.layer);
            }
            return;
        };
        if self.selection.contains(id) {
            return;
        }
        self.drop_selection();
        for member in selection::expand_to_group(doc, id) {
            self.selection.insert(member);
        }
    }

    // ---- グリップ編集（Issue #30、ADR-0045） --------------------------------

    /// グリップを掴んでいるか。
    #[must_use]
    pub fn is_gripping(&self) -> bool {
        self.tool.as_ref().is_some_and(|t| t.grip().is_some())
    }

    /// 選択からグリップを出す条件のうち、ツールの状態以外（選択待ちでない・選択が空でない・上限以下）。
    fn grips_allowed_for_selection(&self, doc: &Document) -> bool {
        !self.awaiting_selection && !self.selection.is_empty() && !self.has_too_many_grips(doc)
    }

    fn has_too_many_grips(&self, doc: &Document) -> bool {
        self.selection.len() > MAX_GRIP_SELECTION
            && self.shown_grips.count(doc, &self.selection) > MAX_GRIP_SELECTION
    }

    /// グリップを掴めるか。何も実行していない（選択待ちでもない）・選択が空でない・
    /// 選択数が [`MAX_GRIP_SELECTION`] 以下のときだけ真。
    ///
    /// コマンドの実行中はグリップを出さない（Issue #30 の受け入れ基準）。
    #[must_use]
    pub fn grips_enabled(&self, doc: &Document) -> bool {
        self.tool.is_none() && self.grips_allowed_for_selection(doc)
    }

    /// 選択数が上限を超えたためグリップを出していないか（ステータスバーで知らせる。ユーザー判断 4）。
    #[must_use]
    pub fn grips_suppressed(&self, doc: &Document) -> bool {
        self.tool.is_none() && !self.awaiting_selection && self.has_too_many_grips(doc)
    }

    /// いま描くグリップ。掴める間（[`Self::grips_enabled`]）と、掴んでいる間（掴んだグリップは
    /// [`Self::hot_grips`] で赤く描く）。それ以外は空。
    ///
    /// 編集できない図形（削除・ロック・非表示）には出さない。インプレース編集中に束縛（式）の付いた図形には、
    /// 束縛された値を変えるグリップだけを出さない。束縛の付いた座標を動かしても、`ENDCOMP` で書き戻すと
    /// 式の値で上書きされ、動かした形が黙って消えるため（プロパティパネルと同じ。`grip_is_bound`）。
    ///
    /// `pick_tolerance` は [`Self::click_target`] に渡すのと同じ拾い半径。混み合ったグリップを間引く
    /// 間隔が決まるので、描くときも同じ値を渡す（見えているものと掴めるものを一致させる）。
    #[must_use]
    pub fn grips(&self, doc: &Document, pick_tolerance: f64) -> Rc<[Grip]> {
        let tool_allows = self.tool.as_ref().is_none_or(|t| t.grip().is_some());
        if !tool_allows || !self.grips_allowed_for_selection(doc) {
            return Rc::default();
        }
        let bound = match &self.editing {
            Some(e) => {
                let slots = |id| e.bindings(doc, id).iter().map(|b| b.slot).collect();
                let all = self.selection.iter().map(|id| (id, slots(id)));
                all.filter(|(_, slots): &(_, Vec<_>)| !slots.is_empty())
                    .collect()
            }
            None => Vec::new(),
        };
        self.shown_grips
            .get(doc, &self.selection, bound, pick_tolerance)
    }

    /// 掴んでいるグリップ（赤く描く）。掴んでいなければ空。
    #[must_use]
    pub fn hot_grips(&self) -> Vec<Grip> {
        self.tool
            .as_ref()
            .and_then(|t| t.grip())
            .map(GripTool::grips)
            .unwrap_or_default()
    }

    /// グリップの束を掴む（クリック、またはグリップの上で押してドラッグした時点）。
    ///
    /// コマンド名で始めるコマンドとは別の入口で、**再実行の対象として覚えない**
    /// （`remember_command` しない。空の Enter で GRIP が再実行されると、掴んでいない状態で
    /// 何を動かすのか決まらない）。掴めるのは [`Self::grips_enabled`] の間だけ。
    pub fn start_grip(&mut self, group: &GripGroup, doc: &Document) {
        self.discarded.clear();
        if !self.grips_enabled(doc) {
            return;
        }
        let Some(tool) = GripTool::new(doc, group) else {
            return;
        };
        self.cmdline.dismiss_error();
        if let Some(caution) = tool.caution() {
            self.info_once(caution);
        }
        // 寸法入力の固定は前の基点のもの。掴んだ点から始め直す。
        self.cmdline.reset_dimension();
        self.tool = Some(Box::new(tool));
    }

    /// いま全選択（Ctrl+A / SELECTALL）が効くか。待機中と選択待ち（「オブジェクトを選択」）だけ真。
    ///
    /// 点や値の入力中・図形を指す段階（TRIM など）では効かない（Issue #34 ユーザー判断 3）。
    /// クリックが選択として扱われる段階（[`PickStage::Select`]）と同じ。
    #[must_use]
    pub fn can_select_all(&self) -> bool {
        matches!(self.pick_stage(), PickStage::Select(_))
    }

    /// 選べる図形をすべて選択に足し、選んだ数を案内する（Ctrl+A / SELECTALL の唯一の入口）。
    ///
    /// 対象はクリックで拾える図形と同じ判定（`selection::selectable_ids`）。非表示・ロックされた
    /// レイヤの図形は入らず、グループのうちロック・非表示の一員も入らない（Issue #51 案 A）。
    ///
    /// コンポーネントの編集中は、**編集している中身だけ**を選ぶ（ADR-0079）。外の図形もクリックや
    /// 囲みでは選べるが、全選択してから消す・動かすのは、中身を描き直すとき。外まで入ると、編集とは
    /// 関係の無い図面が消える。前から選んであった外の図形も外す。除いた数は案内に添える。
    ///
    /// 選択は UI の状態なので `Command` にはしない（図面も Undo の履歴も変えない）。
    /// 選択待ちなら選択待ちのまま（Enter で確定すると ERASE などが全部に効く）。
    /// 効かない段階（[`Self::can_select_all`] が偽）では選択を変えずに `false` を返し、使える段階を
    /// 案内する（[`SELECT_ALL_UNAVAILABLE`]。直前の行が同じ案内なら積まない）。
    pub fn select_all(&mut self, doc: &Document) -> bool {
        if !self.can_select_all() {
            self.info_once(SELECT_ALL_UNAVAILABLE);
            return false;
        }
        self.forget_stale_windows();
        let before = self.checkpoint(doc);
        let mut selected = 0;
        let mut outside_edit = 0;
        let mut whole = Vec::new();
        for id in selection::selectable_ids(doc) {
            if self.editing.as_ref().is_none_or(|e| e.contains(id)) {
                whole.push(id);
                selected += 1;
            } else {
                self.selection.remove(id);
                outside_edit += 1;
            }
        }
        self.select_all_whole(whole);
        self.record_selecting(before, false, doc);
        let excluded = doc.entities().len().saturating_sub(selected + outside_edit);
        let empty = unseen::count_empty(doc, self.selection.iter());
        let notice = select_all_notice(selected, outside_edit, excluded, empty);
        self.cmdline.info(notice);
        true
    }

    /// 図面への操作のキー（Ctrl+A / Ctrl+Z / Ctrl+Y / Delete / Ctrl+C など）を実行する。キーを奪う規則は
    /// `cmdline::keys`（持ち主・変換中・モーダル・入力欄が空か）、**効く段階かはここから先**で決める。
    ///
    /// ボタンや打った名前と違い、履歴に入力の行（`> UNDO`）は残さず、空の Enter での再実行の
    /// 対象も変えない（ADR-0044 決定 3 と同じ。続けて描きたいのは直前の作図コマンドなので）。
    pub fn handle_drawing_key(&mut self, key: DrawingKey, doc: &mut Document) {
        match key {
            DrawingKey::SelectAll => {
                self.select_all(doc);
            }
            DrawingKey::Undo if self.undo_window_start() => {}
            DrawingKey::Undo => self.run_immediate(Immediate::Undo, doc),
            DrawingKey::Redo => {
                self.drop_window_start();
                self.run_immediate(Immediate::Redo, doc);
            }
            DrawingKey::Erase => self.erase_selection(doc),
            DrawingKey::Copy => self.copy_selection(None, doc),
            DrawingKey::CopyBase => {
                if self.tool.is_some() {
                    self.interrupt(doc);
                }
                self.begin_tool(Box::new(CopyBaseTool), doc);
            }
            // 押し続けると、切り取った直後に「選んでください」と言うことになる。
            DrawingKey::Cut if self.selection.is_empty() && self.cmdline.is_key_repeat() => {}
            DrawingKey::Cut => self.cut_selection(doc),
            DrawingKey::Paste => self.request_paste(Place::Cursor),
        }
    }

    /// 選んだ図形を消す（Delete）。待機中で選択があるときだけ。それ以外は黙って何もしない。
    ///
    /// 消すこと自体は ERASE に任せる（選択を渡して 1 手進めるだけ）。
    pub fn erase_selection(&mut self, doc: &mut Document) {
        if self.tool.is_some() || self.selection.is_empty() {
            return;
        }
        let count = self.selection.len();
        let kept = selection::kept_note(doc, &self.selection);
        let revision = doc.revision();
        self.tool = Some(Box::new(EraseTool));
        self.feed_tool(StepInput::SelectionReady, doc);
        // 残した一員があれば、数と合わせて ERASE が言っている。
        if doc.revision() != revision && kept.is_empty() {
            // 打った ERASE と違って履歴に何も残らないので、消した数を残す（画面の外の図形も消える）。
            self.cmdline
                .info(format!("{count} 個のオブジェクトを消しました"));
        }
    }

    /// 効かない段階でキーを押されたことなどを案内する。
    ///
    /// 押しっぱなし（キーリピート）や連打で同じ行が履歴（上限 200 行）を埋め、前の案内や
    /// エラーが流れて消えないよう、直前の行が同じ案内なら積まない。間に別の行が入れば、また出す。
    fn info_once(&mut self, text: &str) {
        let repeated = self
            .cmdline
            .history()
            .last()
            .is_some_and(|l| l.kind == LineKind::Info && l.text == text);
        if !repeated {
            self.cmdline.info(text);
        }
    }

    /// キャンバス上で矩形ドラッグによる選択が行われた。
    ///
    /// ツールが囲んだ図形を待っていれば（[`Self::wants_window`]）、選択は変えずにツールへ渡す。
    pub fn handle_rect_select(
        &mut self,
        rect: Aabb,
        mode: WindowMode,
        shift: bool,
        doc: &mut Document,
    ) {
        let is_for_tool = self.wants_window();
        if self.wants_point() && !is_for_tool {
            return;
        }
        if is_for_tool {
            self.cmdline.drop_blank_input();
            if let Some(why) = self.typed_refusal() {
                self.cmdline.error(why);
                return;
            }
        }
        let hits = selection::pick_in_rect(doc, rect, mode);
        self.window_picked(rect, &hits, mode, shift, doc);
    }

    /// 矩形 `rect` で囲み終えた。`hits` は、`mode` で選ばれる図形。
    fn window_picked(
        &mut self,
        rect: Aabb,
        hits: &[EntityId],
        mode: WindowMode,
        shift: bool,
        doc: &mut Document,
    ) {
        if self.wants_window() {
            self.advance(false, false, |tool, ctx| tool.window(hits, ctx), doc);
            return;
        }
        self.forget_stale_windows();
        let before = self.checkpoint(doc);
        let hit_any = !hits.is_empty();
        let members = selection::expand_all_to_groups(doc, hits);
        if shift {
            for member in members {
                self.selection.remove(member);
            }
        } else if mode == WindowMode::Crossing {
            self.selection.extend(members.iter().copied());
            self.crossed.extend(members);
        } else {
            self.select_all_whole(members);
        }

        // STRETCH が使う範囲。交差選択のときだけ、追加選択の場合だけ覚える。
        // Shift での選択解除では範囲を増やさない（動かす対象を広げてしまうため）。何も掛からなかった
        // 窓も数えない（クリックで選んだ図形は丸ごと動くはずが、動く点の無い窓の中だけになってしまう）。
        let widens = mode == WindowMode::Crossing && !shift && hit_any;
        if widens {
            self.crossing_rects.push(rect);
        }
        self.forget_stale_windows();
        // 選び済みの図形に交差窓を重ねると、選択は同じでも STRETCH の動かす点が増えるので 1 手に数える。
        self.record_selecting(before, widens, doc);
    }

    /// 選択待ちを終える。
    fn finish_selection(&mut self, doc: &mut Document) {
        if self.selection.is_empty() {
            self.cmdline.error("オブジェクトが選択されていません");
            self.end_tool();
            return;
        }
        self.cmdline
            .info(format!("{} 個のオブジェクトを選択", self.selection.len()));
        // 選択待ちは、ツールへ渡す `feed_tool` が終わらせる（1 手戻ると選択待ちに戻る）。
        self.feed_tool(StepInput::SelectionReady, doc);
        self.choose_way(doc);
    }
}

/// 図形ごとのレイヤ。無くなっていれば `None`。
fn layers_of(ids: &[EntityId], doc: &Document) -> Vec<Option<LayerId>> {
    let layer = |id: &EntityId| doc.entities().get(*id).map(|e| e.layer);
    ids.iter().map(layer).collect()
}

/// `ids` の、見えている図形の範囲。どこまでも続く作図線は数えない。何も見えていなければ、置いた点。
pub(crate) fn bounds_of(doc: &Document, ids: &[EntityId]) -> Aabb {
    let (defs, layers, limit) = (doc.definitions(), doc.layers(), doc.frame_limit());
    let entities = ids.iter().filter_map(|id| doc.entities().get(*id));
    let bounds = |entity: &Entity| {
        let parts = component::shown_parts(entity, defs, layers, &limit);
        let bounded = parts.filter(|part| part.geom.is_bounded(defs));
        let shown = bounded.map(|part| part.geom.bbox(defs)).reduce(Aabb::union);
        shown.or(match &entity.geom {
            Geometry::Instance(i) => Some(Aabb::from_points([i.placement.origin])),
            _ => None,
        })
    };
    entities.filter_map(bounds).fold(Aabb::EMPTY, Aabb::union)
}

/// 全選択の案内（選んだ数、コンポーネントの編集の外の数、選べない数、選んだうち中身の無い部品の数）。
///
/// 中身の無い部品は描かれないので、言わないと、見えている数と合わない。
///
/// 添え書きは 1 組の括弧にまとめる（「（A）（B）」と並ぶと読みにくい）。
fn select_all_notice(
    selected: usize,
    outside_edit: usize,
    excluded: usize,
    empty: usize,
) -> String {
    let mut notes = Vec::new();
    if outside_edit > 0 {
        notes.push(format!("編集の外の {outside_edit} 個"));
    }
    if excluded > 0 {
        notes.push(format!("非表示・ロック中のレイヤの {excluded} 個"));
    }
    let mut said = Vec::new();
    if !notes.is_empty() {
        said.push(format!("{}は除く", notes.join("と、")));
    }
    if empty > 0 {
        said.push(format!("{empty} 個は、中に図形の無い部品なので見えません"));
    }
    let note = if said.is_empty() {
        String::new()
    } else {
        format!("（{}）", said.join("。"))
    };
    if selected == 0 {
        format!("全選択: 選べるオブジェクトがありません{note}")
    } else {
        format!("全選択: {selected} 個のオブジェクトを選択{note}")
    }
}

#[cfg(test)]
mod calc_tests;

#[cfg(test)]
mod align_tests;

#[cfg(test)]
mod array_tests;

#[cfg(test)]
mod match_tests;

#[cfg(test)]
mod corner_tests;

#[cfg(test)]
mod reference_tests;

#[cfg(test)]
mod draw_arc_tests;

#[cfg(test)]
mod draw_ways_tests;

#[cfg(test)]
mod edit_history_tests;

#[cfg(test)]
mod edit_walk_tests;

#[cfg(test)]
mod empty_enter_tests;

#[cfg(test)]
mod grip_tests;

#[cfg(test)]
pub(crate) mod hint_tests;

#[cfg(test)]
mod typed_click_tests;

#[cfg(test)]
mod join_tests;

#[cfg(test)]
mod break_tests;

#[cfg(test)]
mod lengthen_tests;

#[cfg(test)]
mod layers_tests;

#[cfg(test)]
mod select_all_tests;

#[cfg(test)]
mod huge_tests;

#[cfg(test)]
pub(crate) mod step_back_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use cad_core::geom::tolerance::eq_len;

    fn point(x: f64, y: f64) -> Point2 {
        Point2::new(x, y)
    }

    #[test]
    fn interpret_prefers_coordinates() {
        match Session::interpret("100,50", None, false).unwrap() {
            StepInput::Point(p) => assert!(eq_len(p.x, 100.0) && eq_len(p.y, 50.0)),
            other => panic!("点を期待したが {other:?}"),
        }
    }

    #[test]
    fn interpret_resolves_relative_against_last_point() {
        match Session::interpret("@10,10", Some(point(1.0, 2.0)), false).unwrap() {
            StepInput::Point(p) => assert!(eq_len(p.x, 11.0) && eq_len(p.y, 12.0)),
            other => panic!("点を期待したが {other:?}"),
        }
    }

    #[test]
    fn interpret_falls_back_to_number_then_word() {
        assert_eq!(
            Session::interpret("42.5", None, false),
            Ok(StepInput::Number(42.5))
        );
        assert_eq!(
            Session::interpret("2p", None, false),
            Ok(StepInput::Word("2P".to_owned()))
        );
    }

    /// 全角で入力されたオプションも半角大文字に正規化されること（ADR-0002）。
    #[test]
    fn interpret_normalizes_fullwidth_keywords() {
        assert_eq!(
            Session::interpret("２Ｐ", None, false),
            Ok(StepInput::Word("2P".to_owned()))
        );
    }

    #[test]
    fn unknown_command_reports_error() {
        let mut doc = Document::new();
        let mut s = Session::new();
        s.handle_submission(Submission::Text("NOPE".to_owned()), &mut doc);
        let last = s.cmdline.history().last().unwrap();
        assert_eq!(last.kind, LineKind::Error);
        assert!(last.text.contains("NOPE"));
        assert!(!s.has_active_tool());
    }

    #[test]
    fn empty_enter_without_history_is_reported() {
        let mut doc = Document::new();
        let mut s = Session::new();
        s.handle_submission(Submission::Empty, &mut doc);
        assert!(s
            .cmdline
            .history()
            .any(|l| l.text.contains("再実行できるコマンド")));
    }

    /// 空 Enter で直前のコマンドが再実行されること（指示書の受け入れ基準）。
    #[test]
    fn empty_enter_repeats_last_command() {
        let mut doc = Document::new();
        let mut s = Session::new();

        s.handle_submission(Submission::Text("LINE".to_owned()), &mut doc);
        assert!(s.has_active_tool());
        s.cancel();
        assert!(!s.has_active_tool());

        s.handle_submission(Submission::Empty, &mut doc);
        assert!(s.has_active_tool(), "直前の LINE が再実行されるはず");
        assert_eq!(s.prompt(), tools::create("LINE").unwrap().prompt());
    }

    #[test]
    fn escape_cancels_tool_and_selection() {
        let mut doc = Document::new();
        let mut s = Session::new();
        s.handle_submission(Submission::Text("LINE".to_owned()), &mut doc);
        assert!(s.has_active_tool());

        s.handle_submission(Submission::Cancel, &mut doc);
        assert!(!s.has_active_tool());
        assert!(s.selection.is_empty());
        assert_eq!(s.prompt(), IDLE_PROMPT);
    }

    #[test]
    fn undo_and_redo_run_immediately() {
        let mut doc = Document::new();
        let mut s = Session::new();

        // 何も無い状態の UNDO は「取り消せません」。
        s.handle_submission(Submission::Text("U".to_owned()), &mut doc);
        assert!(!s.has_active_tool(), "UNDO はツールを起動しない");
        assert!(s
            .cmdline
            .history()
            .any(|l| l.text.contains("これ以上取り消せません")));
    }

    /// 選択が必要なコマンドは、選択が空なら選択待ちに入ること。
    #[test]
    fn editing_command_enters_selection_phase() {
        let mut doc = Document::new();
        let mut s = Session::new();
        s.handle_submission(Submission::Text("ERASE".to_owned()), &mut doc);
        assert_eq!(s.prompt(), SELECT_PROMPT);
        assert!(!s.wants_point(), "選択待ち中は点入力を受け付けない");
    }

    /// 選択待ちで何も選ばずに Enter するとコマンドが終了すること。
    #[test]
    fn empty_selection_aborts_editing_command() {
        let mut doc = Document::new();
        let mut s = Session::new();
        s.handle_submission(Submission::Text("ERASE".to_owned()), &mut doc);
        s.handle_submission(Submission::Empty, &mut doc);
        assert!(!s.has_active_tool());
        assert!(s
            .cmdline
            .history()
            .any(|l| l.text.contains("選択されていません")));
    }
}

#[cfg(test)]
mod flow_tests {
    //! コマンドラインからの入力だけでコマンドを一通り走らせ、
    //! 図面の結果と Undo/Redo の巻き戻りを検証する。
    //!
    //! `Session` はコマンドラインの文字列入力とキャンバスのクリックの両方を
    //! 同じ経路で処理するので、文字列入力だけで作図の全経路を通せる。

    use super::*;
    use cad_core::geom::tolerance::eq_len;

    fn feed(s: &mut Session, doc: &mut Document, text: &str) {
        s.handle_submission(Submission::Text(text.to_owned()), doc);
    }

    fn enter(s: &mut Session, doc: &mut Document) {
        s.handle_submission(Submission::Empty, doc);
    }

    fn setup() -> (Session, Document) {
        (Session::new(), Document::new())
    }

    /// 図面に入っている図形を種別名で列挙する。
    fn type_names(doc: &Document) -> Vec<&'static str> {
        doc.entities()
            .iter()
            .map(|(_, e)| e.geom.type_name())
            .collect()
    }

    #[test]
    fn line_draws_consecutive_segments() {
        let (mut s, mut doc) = setup();
        feed(&mut s, &mut doc, "L");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "10,0");
        feed(&mut s, &mut doc, "10,10");
        enter(&mut s, &mut doc);

        assert_eq!(doc.entities().len(), 2, "連続線分が 2 本できるはず");
        assert!(!s.has_active_tool());
    }

    /// LINE の `C` が始点まで閉じること。
    #[test]
    fn line_close_option_adds_closing_segment() {
        let (mut s, mut doc) = setup();
        feed(&mut s, &mut doc, "L");
        for p in ["0,0", "10,0", "10,10"] {
            feed(&mut s, &mut doc, p);
        }
        feed(&mut s, &mut doc, "C");

        assert_eq!(doc.entities().len(), 3, "2 本 + 閉じる 1 本");
        assert!(!s.has_active_tool());
    }

    /// 相対座標と相対極座標の 3 形式がすべて動くこと（受け入れ基準）。
    #[test]
    fn all_three_coordinate_forms_work() {
        let (mut s, mut doc) = setup();
        feed(&mut s, &mut doc, "L");
        feed(&mut s, &mut doc, "0,0"); // 絶対
        feed(&mut s, &mut doc, "@10,0"); // 相対
        feed(&mut s, &mut doc, "@10<90"); // 相対極
        enter(&mut s, &mut doc);

        assert_eq!(doc.entities().len(), 2);
        // 終点が (10, 10) になっているはず。
        let last = doc.entities().iter().last().unwrap().1;
        let cad_core::Geometry::Line(l) = &last.geom else {
            panic!("線分のはず");
        };
        assert!(eq_len(l.b.x, 10.0), "x = {}", l.b.x);
        assert!(eq_len(l.b.y, 10.0), "y = {}", l.b.y);
    }

    #[test]
    fn circle_center_radius() {
        let (mut s, mut doc) = setup();
        feed(&mut s, &mut doc, "C");
        feed(&mut s, &mut doc, "5,5");
        feed(&mut s, &mut doc, "10");

        assert_eq!(type_names(&doc), vec!["CIRCLE"]);
        let cad_core::Geometry::Circle(c) = &doc.entities().iter().next().unwrap().1.geom else {
            panic!("円のはず");
        };
        assert!(eq_len(c.radius, 10.0));
    }

    /// CIRCLE の `D`（直径）オプション。
    #[test]
    fn circle_diameter_option() {
        let (mut s, mut doc) = setup();
        feed(&mut s, &mut doc, "CIRCLE");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "D");
        feed(&mut s, &mut doc, "20");

        let cad_core::Geometry::Circle(c) = &doc.entities().iter().next().unwrap().1.geom else {
            panic!("円のはず");
        };
        assert!(eq_len(c.radius, 10.0), "直径 20 なら半径 10: {}", c.radius);
    }

    /// CIRCLE の `2P`（2 点）オプション。
    #[test]
    fn circle_two_point_option() {
        let (mut s, mut doc) = setup();
        feed(&mut s, &mut doc, "CIRCLE");
        feed(&mut s, &mut doc, "2P");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "20,0");

        let cad_core::Geometry::Circle(c) = &doc.entities().iter().next().unwrap().1.geom else {
            panic!("円のはず");
        };
        assert!(eq_len(c.radius, 10.0));
        assert!(eq_len(c.center.x, 10.0) && eq_len(c.center.y, 0.0));
    }

    #[test]
    fn arc_from_three_points() {
        let (mut s, mut doc) = setup();
        feed(&mut s, &mut doc, "A");
        feed(&mut s, &mut doc, "10,0");
        feed(&mut s, &mut doc, "0,10");
        feed(&mut s, &mut doc, "-10,0");

        assert_eq!(type_names(&doc), vec!["ARC"]);
    }

    /// 同一直線上の 3 点は弾かれ、やり直せること。
    #[test]
    fn arc_rejects_collinear_points() {
        let (mut s, mut doc) = setup();
        feed(&mut s, &mut doc, "A");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "10,0");
        feed(&mut s, &mut doc, "20,0");

        assert!(doc.entities().is_empty(), "円弧はできないはず");
        assert!(s.has_active_tool(), "3 点目をやり直せるはず");
        assert!(s.cmdline.history().any(|l| l.kind == LineKind::Error));

        // 別の点なら成功する。
        feed(&mut s, &mut doc, "10,10");
        assert_eq!(type_names(&doc), vec!["ARC"]);
    }

    #[test]
    fn rectangle_creates_closed_polyline() {
        let (mut s, mut doc) = setup();
        feed(&mut s, &mut doc, "REC");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "10,20");

        assert_eq!(type_names(&doc), vec!["LWPOLYLINE"]);
        let cad_core::Geometry::Polyline(p) = &doc.entities().iter().next().unwrap().1.geom else {
            panic!("ポリラインのはず");
        };
        assert!(p.closed);
        assert_eq!(p.vertex_count(), 4);
    }

    #[test]
    fn polyline_commits_single_entity_on_enter() {
        let (mut s, mut doc) = setup();
        feed(&mut s, &mut doc, "PL");
        for p in ["0,0", "10,0", "10,10"] {
            feed(&mut s, &mut doc, p);
            // 確定するまで図面には入らない。
            assert!(doc.entities().is_empty());
        }
        enter(&mut s, &mut doc);

        assert_eq!(type_names(&doc), vec!["LWPOLYLINE"], "全体で 1 要素になる");
    }

    /// ERASE が選択したものを消し、Undo で戻ること。
    #[test]
    fn erase_and_undo() {
        let (mut s, mut doc) = setup();
        feed(&mut s, &mut doc, "L");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "10,0");
        enter(&mut s, &mut doc);
        assert_eq!(doc.entities().len(), 1);

        let id = doc.entities().ids().next().unwrap();
        s.selection.insert(id);
        feed(&mut s, &mut doc, "E");

        assert!(doc.entities().is_empty(), "選択済みなら即削除される");

        feed(&mut s, &mut doc, "U");
        assert_eq!(doc.entities().len(), 1);
        assert_eq!(
            doc.entities().ids().next(),
            Some(id),
            "Undo で EntityId も復元されること"
        );
    }

    /// MOVE が図形を動かし、Undo で元に戻ること。
    #[test]
    fn move_and_undo_restores_position() {
        let (mut s, mut doc) = setup();
        feed(&mut s, &mut doc, "L");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "10,0");
        enter(&mut s, &mut doc);

        let id = doc.entities().ids().next().unwrap();
        s.selection.insert(id);
        feed(&mut s, &mut doc, "M");
        feed(&mut s, &mut doc, "0,0"); // 基点
        feed(&mut s, &mut doc, "5,5"); // 目的点

        let cad_core::Geometry::Line(l) = &doc.entities().get(id).unwrap().geom else {
            panic!("線分のはず");
        };
        assert!(eq_len(l.a.x, 5.0) && eq_len(l.a.y, 5.0), "移動しているはず");

        feed(&mut s, &mut doc, "U");
        let cad_core::Geometry::Line(l) = &doc.entities().get(id).unwrap().geom else {
            panic!("線分のはず");
        };
        assert!(eq_len(l.a.x, 0.0) && eq_len(l.a.y, 0.0), "Undo で戻るはず");
    }

    /// COPY は複数回続けて複写できること（指示書の要求）。
    #[test]
    fn copy_continues_for_multiple_copies() {
        let (mut s, mut doc) = setup();
        feed(&mut s, &mut doc, "L");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "10,0");
        enter(&mut s, &mut doc);

        s.selection.insert(doc.entities().ids().next().unwrap());
        feed(&mut s, &mut doc, "CO");
        feed(&mut s, &mut doc, "0,0"); // 基点
        feed(&mut s, &mut doc, "0,10");
        assert_eq!(doc.entities().len(), 2);
        assert!(s.has_active_tool(), "続けて複写できるはず");

        feed(&mut s, &mut doc, "0,20");
        assert_eq!(doc.entities().len(), 3);

        enter(&mut s, &mut doc);
        assert!(!s.has_active_tool());

        // Undo で 1 回分ずつ戻る。
        feed(&mut s, &mut doc, "U");
        assert_eq!(doc.entities().len(), 2);
        feed(&mut s, &mut doc, "U");
        assert_eq!(doc.entities().len(), 1);
    }

    /// すべての作図コマンドが Undo/Redo で正しく巻き戻ること（受け入れ基準）。
    #[test]
    fn every_draw_command_round_trips_through_undo_redo() {
        let cases: Vec<(&str, Vec<&str>)> = vec![
            ("L", vec!["0,0", "10,0", ""]),
            ("C", vec!["0,0", "5"]),
            ("A", vec!["10,0", "0,10", "-10,0"]),
            ("REC", vec!["0,0", "10,10"]),
            ("PL", vec!["0,0", "10,0", "10,10", ""]),
        ];

        for (cmd, inputs) in cases {
            let (mut s, mut doc) = setup();
            feed(&mut s, &mut doc, cmd);
            for i in inputs {
                if i.is_empty() {
                    enter(&mut s, &mut doc);
                } else {
                    feed(&mut s, &mut doc, i);
                }
            }
            let after_draw = doc.entities().len();
            assert!(after_draw > 0, "{cmd}: 図形ができていない");

            // すべて取り消す。
            while doc.history().can_undo() {
                doc.undo().unwrap();
            }
            assert!(doc.entities().is_empty(), "{cmd}: Undo で空にならない");

            // すべてやり直す。
            while doc.history().can_redo() {
                doc.redo().unwrap();
            }
            assert_eq!(
                doc.entities().len(),
                after_draw,
                "{cmd}: Redo で元に戻らない"
            );
        }
    }

    /// 空 Enter による直前コマンドの再実行が、作図まで通ること。
    #[test]
    fn repeat_last_command_draws_again() {
        let (mut s, mut doc) = setup();
        feed(&mut s, &mut doc, "REC");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "10,10");
        assert_eq!(doc.entities().len(), 1);

        enter(&mut s, &mut doc); // 直前の RECTANGLE を再実行
        feed(&mut s, &mut doc, "20,20");
        feed(&mut s, &mut doc, "30,30");
        assert_eq!(doc.entities().len(), 2, "再実行で 2 つ目が描けるはず");
    }

    /// 不正なオプションはエラーになり、コマンドは続行すること。
    #[test]
    fn invalid_option_keeps_tool_running() {
        let (mut s, mut doc) = setup();
        feed(&mut s, &mut doc, "C");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "XYZ");

        assert!(s.has_active_tool(), "エラーでもコマンドは続く");
        assert!(s.cmdline.history().any(|l| l.kind == LineKind::Error));

        feed(&mut s, &mut doc, "5");
        assert_eq!(doc.entities().len(), 1);
    }

    /// 基準点が無い状態の相対座標は、的確なエラーになること。
    #[test]
    fn relative_coordinate_without_base_reports_clearly() {
        let (mut s, mut doc) = setup();
        feed(&mut s, &mut doc, "L");
        feed(&mut s, &mut doc, "@10,10");

        assert!(doc.entities().is_empty());
        assert!(s
            .cmdline
            .history()
            .any(|l| l.text.contains("相対座標は使えません")));
    }

    /// 交差窓で選ぶと、その矩形が STRETCH の範囲として記録されること。
    #[test]
    fn crossing_selection_records_its_rectangle() {
        let (mut s, mut doc) = setup();
        feed(&mut s, &mut doc, "L");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "100,0");
        enter(&mut s, &mut doc);

        let r = Aabb::new(Point2::new(-5.0, -5.0), Point2::new(5.0, 5.0));
        s.handle_rect_select(r, WindowMode::Crossing, false, &mut doc);
        assert_eq!(s.crossing_rects.len(), 1);
        assert_eq!(s.selection.len(), 1);

        // 窓選択では範囲を増やさない。
        s.handle_rect_select(
            Aabb::new(Point2::new(-200.0, -200.0), Point2::new(200.0, 200.0)),
            WindowMode::Window,
            false,
            &mut doc,
        );
        assert_eq!(s.crossing_rects.len(), 1, "窓選択は範囲に数えない");
    }

    /// **STRETCH の本体。** 交差範囲に入っている端点だけが動くこと。
    #[test]
    fn stretch_moves_only_endpoints_inside_the_crossing_region() {
        let (mut s, mut doc) = setup();
        feed(&mut s, &mut doc, "L");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "100,0");
        enter(&mut s, &mut doc);
        let id = doc.entities().ids().next().unwrap();

        // 始点 (0,0) だけを囲む交差窓。
        s.handle_rect_select(
            Aabb::new(Point2::new(-5.0, -5.0), Point2::new(5.0, 5.0)),
            WindowMode::Crossing,
            false,
            &mut doc,
        );

        feed(&mut s, &mut doc, "S");
        feed(&mut s, &mut doc, "0,0"); // 基点
        feed(&mut s, &mut doc, "0,50"); // 目的点

        let cad_core::Geometry::Line(l) = &doc.entities().get(id).unwrap().geom else {
            panic!("線分のはず");
        };
        assert!(
            eq_len(l.a.x, 0.0) && eq_len(l.a.y, 50.0),
            "始点は動く: {:?}",
            l.a
        );
        assert!(
            eq_len(l.b.x, 100.0) && eq_len(l.b.y, 0.0),
            "範囲外の終点は動かない: {:?}",
            l.b
        );
    }

    /// STRETCH が Undo で完全に戻ること。
    #[test]
    fn stretch_undo_restores_original_geometry() {
        let (mut s, mut doc) = setup();
        feed(&mut s, &mut doc, "L");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "100,0");
        enter(&mut s, &mut doc);
        let id = doc.entities().ids().next().unwrap();
        let before = doc.entities().get(id).unwrap().geom.clone();

        s.handle_rect_select(
            Aabb::new(Point2::new(-5.0, -5.0), Point2::new(5.0, 5.0)),
            WindowMode::Crossing,
            false,
            &mut doc,
        );
        feed(&mut s, &mut doc, "S");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "10,20");
        assert_ne!(doc.entities().get(id).unwrap().geom, before);

        feed(&mut s, &mut doc, "U");
        assert_eq!(
            doc.entities().get(id).unwrap().geom,
            before,
            "Undo で完全に元へ戻ること"
        );
    }

    /// 交差窓を使わずクリックで選んだ場合は、図形が丸ごと動くこと（AutoCAD と同じ）。
    #[test]
    fn stretch_without_crossing_region_moves_whole_entity() {
        let (mut s, mut doc) = setup();
        feed(&mut s, &mut doc, "L");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "100,0");
        enter(&mut s, &mut doc);
        let id = doc.entities().ids().next().unwrap();

        // クリック相当。範囲は記録されない。
        s.handle_click(
            Point2::new(50.0, 0.0),
            false,
            1.0,
            &mut doc,
            &mut selection::ScanAll,
        );
        assert_eq!(s.selection.len(), 1);
        assert!(s.crossing_rects.is_empty());

        feed(&mut s, &mut doc, "S");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "0,10");

        let cad_core::Geometry::Line(l) = &doc.entities().get(id).unwrap().geom else {
            panic!("線分のはず");
        };
        assert!(eq_len(l.a.y, 10.0) && eq_len(l.b.y, 10.0), "両端が動くはず");
        assert!(eq_len(l.a.x, 0.0) && eq_len(l.b.x, 100.0), "x は変わらない");
    }

    /// 交差窓を複数回重ねられること（AutoCAD の挙動）。
    #[test]
    fn multiple_crossing_windows_accumulate() {
        let (mut s, mut doc) = setup();
        feed(&mut s, &mut doc, "L");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "100,0");
        enter(&mut s, &mut doc);
        let id = doc.entities().ids().next().unwrap();

        // 両端をそれぞれ別の交差窓で囲む。
        for center in [0.0, 100.0] {
            s.handle_rect_select(
                Aabb::new(
                    Point2::new(center - 5.0, -5.0),
                    Point2::new(center + 5.0, 5.0),
                ),
                WindowMode::Crossing,
                false,
                &mut doc,
            );
        }
        assert_eq!(s.crossing_rects.len(), 2);

        feed(&mut s, &mut doc, "S");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "0,7");

        let cad_core::Geometry::Line(l) = &doc.entities().get(id).unwrap().geom else {
            panic!("線分のはず");
        };
        assert!(eq_len(l.a.y, 7.0) && eq_len(l.b.y, 7.0), "両端とも動くはず");
    }

    /// コマンドを切り替えたら前の範囲を引きずらないこと。
    #[test]
    fn starting_a_new_command_clears_the_previous_region() {
        let (mut s, mut doc) = setup();
        feed(&mut s, &mut doc, "L");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "100,0");
        enter(&mut s, &mut doc);

        s.handle_rect_select(
            Aabb::new(Point2::new(-5.0, -5.0), Point2::new(5.0, 5.0)),
            WindowMode::Crossing,
            false,
            &mut doc,
        );
        assert_eq!(s.crossing_rects.len(), 1);

        s.cancel();
        assert!(s.crossing_rects.is_empty(), "Esc で範囲も捨てる");
    }

    /// 短縮入力がコマンド起動まで届くこと（Issue #5）。
    ///
    /// `CommandLine` が候補を解決して正式名を渡すので、`Session` から見ると
    /// 「LINE が来た」のと同じになる。ここではその正式名で起動できることを確かめる。
    #[test]
    fn canonical_name_from_a_suggestion_starts_the_tool() {
        let (mut s, mut doc) = setup();
        feed(&mut s, &mut doc, "LINE");
        assert!(s.has_active_tool());
        assert_eq!(s.prompt(), tools::create("LINE").unwrap().prompt());
    }

    /// エイリアス 1 文字でも起動できること。
    /// 候補が未選択でも先頭が実行される仕組みと合わせて、`L` + Enter で LINE が始まる。
    #[test]
    fn single_letter_alias_starts_the_tool() {
        for (alias, expected) in [("L", "LINE"), ("C", "CIRCLE"), ("S", "STRETCH")] {
            let (mut s, mut doc) = setup();
            feed(&mut s, &mut doc, alias);
            assert!(s.has_active_tool(), "{alias} でツールが起動しない");
            assert_eq!(
                s.cmdline.last_command(),
                Some(expected),
                "{alias} は {expected} を起動するはず"
            );
        }
    }

    /// 図形を 1 つ作って選択した状態を用意する。
    fn setup_with_selected_line() -> (Session, Document, cad_core::EntityId) {
        let (mut s, mut doc) = setup();
        feed(&mut s, &mut doc, "L");
        feed(&mut s, &mut doc, "10,0");
        feed(&mut s, &mut doc, "20,0");
        enter(&mut s, &mut doc);
        let id = doc.entities().ids().next().unwrap();
        s.selection.insert(id);
        (s, doc, id)
    }

    fn line_of(doc: &Document, id: cad_core::EntityId) -> cad_core::geom::Line {
        match &doc.entities().get(id).unwrap().geom {
            cad_core::Geometry::Line(l) => *l,
            other => panic!("線分のはず: {other:?}"),
        }
    }

    /// ROTATE が原点まわりに 90 度回すこと。
    #[test]
    fn rotate_turns_the_selection_by_the_given_angle() {
        let (mut s, mut doc, id) = setup_with_selected_line();
        feed(&mut s, &mut doc, "RO");
        feed(&mut s, &mut doc, "0,0"); // 基点
        feed(&mut s, &mut doc, "90"); // 度で指定

        let l = line_of(&doc, id);
        // (10,0) -> (0,10) / (20,0) -> (0,20)
        assert!(eq_len(l.a.x, 0.0) && eq_len(l.a.y, 10.0), "始点: {:?}", l.a);
        assert!(eq_len(l.b.x, 0.0) && eq_len(l.b.y, 20.0), "終点: {:?}", l.b);

        feed(&mut s, &mut doc, "U");
        let l = line_of(&doc, id);
        assert!(eq_len(l.a.x, 10.0) && eq_len(l.a.y, 0.0), "Undo で戻る");
    }

    /// ROTATE の C オプションで元図形が残ること。
    #[test]
    fn rotate_copy_option_keeps_the_original() {
        let (mut s, mut doc, id) = setup_with_selected_line();
        feed(&mut s, &mut doc, "RO");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "C");
        feed(&mut s, &mut doc, "90");

        assert_eq!(doc.entities().len(), 2, "複製されて 2 つになるはず");
        let l = line_of(&doc, id);
        assert!(
            eq_len(l.a.x, 10.0) && eq_len(l.a.y, 0.0),
            "元は動かない: {:?}",
            l.a
        );
    }

    /// SCALE が基点を中心に倍率をかけること。
    #[test]
    fn scale_resizes_about_the_base_point() {
        let (mut s, mut doc, id) = setup_with_selected_line();
        feed(&mut s, &mut doc, "SC");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "2");

        let l = line_of(&doc, id);
        assert!(eq_len(l.a.x, 20.0), "始点 x: {}", l.a.x);
        assert!(eq_len(l.b.x, 40.0), "終点 x: {}", l.b.x);
    }

    /// 0 と負の尺度は拒否され、コマンドは続くこと。
    #[test]
    fn scale_rejects_zero_and_negative_factors() {
        for bad in ["0", "-2"] {
            let (mut s, mut doc, id) = setup_with_selected_line();
            feed(&mut s, &mut doc, "SC");
            feed(&mut s, &mut doc, "0,0");
            feed(&mut s, &mut doc, bad);

            assert!(s.has_active_tool(), "{bad}: エラーでもコマンドは続く");
            assert!(
                s.cmdline.history().any(|l| l.kind == LineKind::Error),
                "{bad}: エラーが出るはず"
            );
            let l = line_of(&doc, id);
            assert!(eq_len(l.a.x, 10.0), "{bad}: 図形は変わらない");

            // 続けて正しい値を入れれば通る。
            feed(&mut s, &mut doc, "2");
            assert!(eq_len(line_of(&doc, id).a.x, 20.0));
        }
    }

    /// MIRROR の既定は「元を残す」こと（AutoCAD と同じ）。
    #[test]
    fn mirror_keeps_the_original_by_default() {
        let (mut s, mut doc, id) = setup_with_selected_line();
        feed(&mut s, &mut doc, "MI");
        feed(&mut s, &mut doc, "0,0"); // 軸 1 点目
        feed(&mut s, &mut doc, "0,10"); // 軸 2 点目（Y 軸）
        enter(&mut s, &mut doc); // 既定 = 残す

        assert_eq!(doc.entities().len(), 2, "鏡像が増えて 2 つになる");
        let l = line_of(&doc, id);
        assert!(eq_len(l.a.x, 10.0), "元は動かない: {}", l.a.x);

        // 追加されたほうが反転している。
        let mirrored = doc.entities().iter().last().unwrap().1;
        let cad_core::Geometry::Line(m) = &mirrored.geom else {
            panic!("線分のはず");
        };
        assert!(eq_len(m.a.x, -10.0), "鏡像の x が反転: {}", m.a.x);
    }

    /// MIRROR で Y を指定すると元が消えること。
    #[test]
    fn mirror_with_yes_erases_the_original() {
        let (mut s, mut doc, id) = setup_with_selected_line();
        feed(&mut s, &mut doc, "MI");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "0,10");
        feed(&mut s, &mut doc, "Y");

        assert_eq!(doc.entities().len(), 1, "増えない");
        let l = line_of(&doc, id);
        assert!(eq_len(l.a.x, -10.0), "元の図形が反転している: {}", l.a.x);
    }

    /// 3 コマンドともエイリアスで起動し、Undo で完全に戻ること。
    #[test]
    fn transform_commands_round_trip_through_undo() {
        let cases: Vec<(&str, Vec<&str>)> = vec![
            ("RO", vec!["0,0", "45"]),
            ("SC", vec!["0,0", "3"]),
            ("MI", vec!["0,0", "0,10", "Y"]),
        ];

        for (alias, inputs) in cases {
            let (mut s, mut doc, id) = setup_with_selected_line();
            let before = doc.entities().get(id).unwrap().geom.clone();

            feed(&mut s, &mut doc, alias);
            for i in inputs {
                feed(&mut s, &mut doc, i);
            }
            assert_ne!(
                doc.entities().get(id).unwrap().geom,
                before,
                "{alias}: 変換されていない"
            );

            feed(&mut s, &mut doc, "U");
            assert_eq!(
                doc.entities().get(id).unwrap().geom,
                before,
                "{alias}: Undo で戻らない"
            );
        }
    }

    /// XLINE が 2 点指定で作れること。
    #[test]
    fn xline_from_two_points() {
        let (mut s, mut doc) = setup();
        feed(&mut s, &mut doc, "XL");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "10,10");

        assert_eq!(type_names(&doc), vec!["XLINE"]);
        assert!(!s.has_active_tool());
    }

    /// 水平・垂直・角度のオプションが動くこと。
    #[test]
    fn xline_options_produce_the_expected_direction() {
        use cad_core::geom::tolerance::eq_angle;
        use std::f64::consts::{FRAC_PI_2, FRAC_PI_4};

        for (inputs, expected) in [
            (vec!["H", "0,0"], 0.0),
            (vec!["V", "0,0"], FRAC_PI_2),
            (vec!["A", "45", "0,0"], FRAC_PI_4),
        ] {
            let (mut s, mut doc) = setup();
            feed(&mut s, &mut doc, "XL");
            for i in &inputs {
                feed(&mut s, &mut doc, i);
            }
            let cad_core::Geometry::Xline(x) = &doc.entities().iter().next().unwrap().1.geom else {
                panic!("作図線のはず（入力: {inputs:?}）");
            };
            assert!(
                eq_angle(x.angle(), expected),
                "{inputs:?}: 角度が {} で期待は {expected}",
                x.angle()
            );
        }
    }

    /// **作図線は図面範囲に影響しないこと。**
    ///
    /// 影響すると ZOOM EXTENTS が無限に飛んで使い物にならなくなる。
    #[test]
    fn xline_does_not_affect_drawing_extents() {
        let (mut s, mut doc) = setup();
        feed(&mut s, &mut doc, "L");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "10,0");
        enter(&mut s, &mut doc);
        let before = doc.bbox();

        feed(&mut s, &mut doc, "XL");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "1,1");

        assert_eq!(doc.entities().len(), 2, "作図線は追加されている");
        assert_eq!(doc.bbox(), before, "図面範囲は変わらない");
    }

    /// 作図線が Undo で消えること。
    #[test]
    fn xline_undo() {
        let (mut s, mut doc) = setup();
        feed(&mut s, &mut doc, "XL");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "1,1");
        assert_eq!(doc.entities().len(), 1);

        feed(&mut s, &mut doc, "U");
        assert!(doc.entities().is_empty());
    }

    /// 同じ点を 2 回指定すると拒否され、コマンドが続くこと。
    #[test]
    fn xline_rejects_identical_points() {
        let (mut s, mut doc) = setup();
        feed(&mut s, &mut doc, "XL");
        feed(&mut s, &mut doc, "5,5");
        feed(&mut s, &mut doc, "5,5");

        assert!(doc.entities().is_empty());
        assert!(s.has_active_tool(), "やり直せるはず");
        assert!(s.cmdline.history().any(|l| l.kind == LineKind::Error));
    }

    /// 線分を 2 本描いて両方選択した状態を用意する。
    fn setup_with_two_selected_lines() -> (Session, Document, Vec<cad_core::EntityId>) {
        let (mut s, mut doc) = setup();
        feed(&mut s, &mut doc, "L");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "10,0");
        enter(&mut s, &mut doc);
        feed(&mut s, &mut doc, "L");
        feed(&mut s, &mut doc, "0,10");
        feed(&mut s, &mut doc, "10,10");
        enter(&mut s, &mut doc);

        let ids: Vec<_> = doc.entities().ids().collect();
        for id in &ids {
            s.selection.insert(*id);
        }
        (s, doc, ids)
    }

    /// GROUP が選択をまとめ、既定名が付くこと。
    #[test]
    fn group_creates_a_group_with_a_default_name() {
        let (mut s, mut doc, ids) = setup_with_two_selected_lines();
        feed(&mut s, &mut doc, "G");
        enter(&mut s, &mut doc); // 既定名

        assert_eq!(doc.groups().len(), 1);
        let gid = doc
            .groups()
            .by_name("グループ1")
            .expect("既定名で作られるはず");
        for id in &ids {
            assert_eq!(doc.entities().get(*id).unwrap().group, Some(gid));
        }
    }

    /// 名前を指定してグループ化できること。
    #[test]
    fn group_accepts_an_explicit_name() {
        let (mut s, mut doc, _) = setup_with_two_selected_lines();
        feed(&mut s, &mut doc, "G");
        feed(&mut s, &mut doc, "WALL");
        assert!(doc.groups().by_name("WALL").is_some());
    }

    /// **グループの一員をクリックすると全体が選択されること**（AutoCAD の既定）。
    #[test]
    fn clicking_one_member_selects_the_whole_group() {
        let (mut s, mut doc, ids) = setup_with_two_selected_lines();
        feed(&mut s, &mut doc, "G");
        enter(&mut s, &mut doc);

        s.selection.clear();
        // 1 本目の線の上をクリックする。
        s.handle_click(
            Point2::new(5.0, 0.0),
            false,
            1.0,
            &mut doc,
            &mut selection::ScanAll,
        );

        assert_eq!(s.selection.len(), 2, "グループ全体が選ばれるはず");
        for id in &ids {
            assert!(s.selection.contains(*id));
        }
    }

    /// UNGROUP で解除され、要素は残ること。
    #[test]
    fn ungroup_releases_the_group_but_keeps_entities() {
        let (mut s, mut doc, ids) = setup_with_two_selected_lines();
        feed(&mut s, &mut doc, "G");
        enter(&mut s, &mut doc);
        assert_eq!(doc.groups().len(), 1);

        feed(&mut s, &mut doc, "UNG");
        enter(&mut s, &mut doc);

        assert_eq!(doc.groups().len(), 0, "グループは消える");
        assert_eq!(doc.entities().len(), 2, "要素は残る");
        for id in &ids {
            assert!(doc.entities().get(*id).unwrap().group.is_none());
        }
    }

    /// グループ操作が Undo で完全に戻ること。
    #[test]
    fn group_and_ungroup_round_trip_through_undo() {
        let (mut s, mut doc, ids) = setup_with_two_selected_lines();

        feed(&mut s, &mut doc, "G");
        enter(&mut s, &mut doc);
        let gid = doc.groups().by_name("グループ1").unwrap();

        feed(&mut s, &mut doc, "U"); // グループ化を取り消す
        assert_eq!(doc.groups().len(), 0);
        for id in &ids {
            assert!(doc.entities().get(*id).unwrap().group.is_none());
        }

        feed(&mut s, &mut doc, "REDO");
        assert_eq!(doc.groups().len(), 1);
        assert_eq!(doc.entities().get(ids[0]).unwrap().group, Some(gid));
    }

    /// EXPLODE がポリラインを線分へ分解すること。
    #[test]
    fn explode_splits_a_polyline_into_lines() {
        let (mut s, mut doc) = setup();
        feed(&mut s, &mut doc, "REC");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "10,10");
        assert_eq!(type_names(&doc), vec!["LWPOLYLINE"]);

        let id = doc.entities().ids().next().unwrap();
        s.selection.insert(id);
        feed(&mut s, &mut doc, "X");

        assert_eq!(doc.entities().len(), 4, "閉じた矩形なので 4 本");
        assert!(type_names(&doc).iter().all(|n| *n == "LINE"));
    }

    /// EXPLODE が Undo で戻ること。
    #[test]
    fn explode_undo_restores_the_polyline() {
        let (mut s, mut doc) = setup();
        feed(&mut s, &mut doc, "REC");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "10,10");
        let id = doc.entities().ids().next().unwrap();
        let before = doc.entities().get(id).unwrap().clone();

        s.selection.insert(id);
        feed(&mut s, &mut doc, "X");
        feed(&mut s, &mut doc, "U");

        assert_eq!(doc.entities().len(), 1);
        assert_eq!(doc.entities().get(id), Some(&before), "同じ ID・内容で戻る");
    }

    /// 分解できないものを選んだらエラーになること。
    #[test]
    fn explode_rejects_entities_that_cannot_be_exploded() {
        let (mut s, mut doc, _) = setup_with_two_selected_lines();
        feed(&mut s, &mut doc, "X");

        assert_eq!(doc.entities().len(), 2, "図面は変わらない");
        assert!(s.cmdline.history().any(|l| l.kind == LineKind::Error));
    }

    /// グループに属していない要素で UNGROUP を実行したらエラーになること。
    #[test]
    fn ungroup_without_a_group_reports_an_error() {
        let (mut s, mut doc, _) = setup_with_two_selected_lines();
        feed(&mut s, &mut doc, "UNG");
        enter(&mut s, &mut doc);
        assert!(s
            .cmdline
            .history()
            .any(|l| l.text.contains("グループに属していません")));
    }

    // ---- 段階 3: TRIM / EXTEND / FILLET / CHAMFER -------------------------
    //
    // この 4 つは「図形をクリックして指す」ことが対話の中心なので、
    // 文字列入力だけでは経路を通せない。`handle_click` を直接叩く。

    /// 拾い半径。テストの図形は座標が離れているので、この程度で取り違えない。
    const PICK: f64 = 0.5;

    /// キャンバスのクリックを模す。
    fn click(s: &mut Session, doc: &mut Document, x: f64, y: f64) {
        s.handle_click(Point2::new(x, y), false, PICK, doc, &mut selection::ScanAll);
    }

    /// 2 点を結ぶ線分を 1 本引く。
    fn draw_line(s: &mut Session, doc: &mut Document, a: &str, b: &str) {
        feed(s, doc, "L");
        feed(s, doc, a);
        feed(s, doc, b);
        enter(s, doc);
    }

    /// 図面に入っている線分を、始点の x 昇順で取り出す。
    fn lines_sorted(doc: &Document) -> Vec<cad_core::geom::Line> {
        let mut out: Vec<_> = doc
            .entities()
            .iter()
            .filter_map(|(_, e)| match &e.geom {
                cad_core::Geometry::Line(l) => Some(*l),
                _ => None,
            })
            .collect();
        out.sort_by(|p, q| {
            p.a.x
                .partial_cmp(&q.a.x)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        out
    }

    /// 横線を縦線で切ると、クリックした側が落ちること。
    ///
    /// ```text
    ///            |            |
    ///  0━━━━━━━━━┿━━ ×  →  0━━┥
    ///            10          10
    /// ```
    #[test]
    fn trim_removes_the_clicked_part_up_to_the_crossing() {
        let (mut s, mut doc) = setup();
        draw_line(&mut s, &mut doc, "0,0", "20,0");
        draw_line(&mut s, &mut doc, "10,-5", "10,5");

        feed(&mut s, &mut doc, "TR");
        click(&mut s, &mut doc, 15.0, 0.0);
        enter(&mut s, &mut doc);

        assert_eq!(doc.entities().len(), 2, "横線 1 本 + 縦線 1 本");
        let trimmed = lines_sorted(&doc)[0];
        assert!(eq_len(trimmed.a.x, 0.0), "始点は残る: {}", trimmed.a.x);
        assert!(eq_len(trimmed.b.x, 10.0), "交点で切れる: {}", trimmed.b.x);
    }

    /// 2 本の縦線に挟まれた中央をクリックすると、線分が 2 本に分断されること。
    #[test]
    fn trim_in_the_middle_splits_the_line_in_two() {
        let (mut s, mut doc) = setup();
        draw_line(&mut s, &mut doc, "0,0", "30,0");
        draw_line(&mut s, &mut doc, "10,-5", "10,5");
        draw_line(&mut s, &mut doc, "20,-5", "20,5");

        feed(&mut s, &mut doc, "TR");
        click(&mut s, &mut doc, 15.0, 0.0);
        enter(&mut s, &mut doc);

        assert_eq!(doc.entities().len(), 4, "横線 2 本 + 縦線 2 本");
        let horizontals: Vec<_> = lines_sorted(&doc)
            .into_iter()
            .filter(|l| eq_len(l.a.y, 0.0) && eq_len(l.b.y, 0.0))
            .collect();
        assert_eq!(horizontals.len(), 2, "真ん中が抜けて 2 本になる");
        assert!(eq_len(horizontals[0].b.x, 10.0));
        assert!(eq_len(horizontals[1].a.x, 20.0));
    }

    /// TRIM は続けて何本でも切れること（`ApplyAndContinue`）。
    #[test]
    fn trim_keeps_running_until_enter() {
        let (mut s, mut doc) = setup();
        draw_line(&mut s, &mut doc, "0,0", "20,0");
        draw_line(&mut s, &mut doc, "0,4", "20,4");
        draw_line(&mut s, &mut doc, "10,-5", "10,9");

        feed(&mut s, &mut doc, "TR");
        click(&mut s, &mut doc, 15.0, 0.0);
        assert!(s.has_active_tool(), "1 本切っても終わらない");
        click(&mut s, &mut doc, 15.0, 4.0);
        assert!(s.has_active_tool());
        enter(&mut s, &mut doc);
        assert!(!s.has_active_tool(), "Enter で終わる");

        for l in lines_sorted(&doc).iter().filter(|l| eq_len(l.a.x, 0.0)) {
            assert!(eq_len(l.b.x, 10.0), "2 本とも切れている: {}", l.b.x);
        }
    }

    /// TRIM の Undo が元の 1 本に戻すこと。
    #[test]
    fn trim_undo_restores_the_original_line() {
        let (mut s, mut doc) = setup();
        draw_line(&mut s, &mut doc, "0,0", "20,0");
        draw_line(&mut s, &mut doc, "10,-5", "10,5");
        let before = lines_sorted(&doc);

        feed(&mut s, &mut doc, "TR");
        click(&mut s, &mut doc, 15.0, 0.0);
        enter(&mut s, &mut doc);
        feed(&mut s, &mut doc, "U");

        assert_eq!(lines_sorted(&doc), before, "切る前の形に戻る");
    }

    /// 交点が無い図形をクリックしたらエラーを出し、図面は変わらないこと。
    #[test]
    fn trim_without_any_crossing_reports_an_error() {
        let (mut s, mut doc) = setup();
        draw_line(&mut s, &mut doc, "0,0", "20,0");
        draw_line(&mut s, &mut doc, "0,5", "20,5");

        feed(&mut s, &mut doc, "TR");
        click(&mut s, &mut doc, 10.0, 0.0);

        assert_eq!(doc.entities().len(), 2, "図面は変わらない");
        assert!(s.cmdline.history().any(|l| l.kind == LineKind::Error));
    }

    /// クリックした側の端が、交点まで伸びること。
    #[test]
    fn extend_grows_the_clicked_end_to_the_boundary() {
        let (mut s, mut doc) = setup();
        draw_line(&mut s, &mut doc, "0,0", "5,0");
        draw_line(&mut s, &mut doc, "10,-5", "10,5");

        feed(&mut s, &mut doc, "EX");
        click(&mut s, &mut doc, 4.0, 0.0); // 終点側をクリック
        enter(&mut s, &mut doc);

        let grown = lines_sorted(&doc)[0];
        assert!(eq_len(grown.a.x, 0.0), "始点は動かない: {}", grown.a.x);
        assert!(eq_len(grown.b.x, 10.0), "境界まで伸びる: {}", grown.b.x);
    }

    /// 始点側をクリックしたら、そちら側が伸びること。
    #[test]
    fn extend_grows_the_start_end_when_clicked_near_it() {
        let (mut s, mut doc) = setup();
        draw_line(&mut s, &mut doc, "10,0", "20,0");
        draw_line(&mut s, &mut doc, "0,-5", "0,5");

        feed(&mut s, &mut doc, "EX");
        click(&mut s, &mut doc, 11.0, 0.0); // 始点側をクリック
        enter(&mut s, &mut doc);

        let grown = lines_sorted(&doc)[0];
        assert!(eq_len(grown.a.x, 0.0), "始点が伸びる: {}", grown.a.x);
        assert!(eq_len(grown.b.x, 20.0), "終点は動かない: {}", grown.b.x);
    }

    /// EXTEND の Undo が元の長さに戻すこと。
    #[test]
    fn extend_undo_restores_the_original_length() {
        let (mut s, mut doc) = setup();
        draw_line(&mut s, &mut doc, "0,0", "5,0");
        draw_line(&mut s, &mut doc, "10,-5", "10,5");
        let before = lines_sorted(&doc);

        feed(&mut s, &mut doc, "EX");
        click(&mut s, &mut doc, 4.0, 0.0);
        enter(&mut s, &mut doc);
        feed(&mut s, &mut doc, "U");

        assert_eq!(lines_sorted(&doc), before, "伸ばす前に戻る");
    }

    /// 伸ばす先に何も無ければエラーを出し、図面は変わらないこと。
    #[test]
    fn extend_without_any_boundary_reports_an_error() {
        let (mut s, mut doc) = setup();
        draw_line(&mut s, &mut doc, "0,0", "5,0");
        draw_line(&mut s, &mut doc, "0,5", "5,5");

        feed(&mut s, &mut doc, "EX");
        click(&mut s, &mut doc, 4.0, 0.0);

        assert_eq!(lines_sorted(&doc)[0].b.x, 5.0, "図面は変わらない");
        assert!(s.cmdline.history().any(|l| l.kind == LineKind::Error));
    }

    /// 直角の角を丸めると、2 本が接点まで縮み、円弧が 1 つ増えること。
    #[test]
    fn fillet_shortens_both_lines_and_inserts_an_arc() {
        let (mut s, mut doc) = setup();
        draw_line(&mut s, &mut doc, "0,0", "10,0");
        draw_line(&mut s, &mut doc, "0,0", "0,10");

        feed(&mut s, &mut doc, "F");
        feed(&mut s, &mut doc, "R"); // 半径を指定
        feed(&mut s, &mut doc, "2");
        click(&mut s, &mut doc, 8.0, 0.0);
        click(&mut s, &mut doc, 0.0, 8.0);
        enter(&mut s, &mut doc);

        assert_eq!(type_names(&doc).len(), 3, "線分 2 本 + 円弧 1 つ");
        let arcs: Vec<_> = doc
            .entities()
            .iter()
            .filter_map(|(_, e)| match &e.geom {
                cad_core::Geometry::Arc(a) => Some(*a),
                _ => None,
            })
            .collect();
        assert_eq!(arcs.len(), 1, "円弧が 1 つできる");
        assert!(eq_len(arcs[0].radius, 2.0), "半径 {}", arcs[0].radius);
        // 半径 2 の角丸めなら、両線分は原点から 2 のところで止まる。
        for l in lines_sorted(&doc) {
            let near = if l.a.x.abs() + l.a.y.abs() < l.b.x.abs() + l.b.y.abs() {
                l.a
            } else {
                l.b
            };
            assert!(
                eq_len(near.x + near.y, 2.0),
                "接点まで縮む: ({}, {})",
                near.x,
                near.y
            );
        }
    }

    /// 半径を指定していないと、既定値（10）が使われること。
    ///
    /// AutoCAD と同じく値はコマンドをまたいで残るので、既定値の存在自体を固定する。
    #[test]
    fn fillet_uses_the_remembered_radius() {
        let (mut s, mut doc) = setup();
        draw_line(&mut s, &mut doc, "0,0", "40,0");
        draw_line(&mut s, &mut doc, "0,0", "0,40");

        feed(&mut s, &mut doc, "F");
        feed(&mut s, &mut doc, "R");
        feed(&mut s, &mut doc, "5");
        click(&mut s, &mut doc, 30.0, 0.0);
        click(&mut s, &mut doc, 0.0, 30.0);
        enter(&mut s, &mut doc);

        // 半径を指定し直さずにもう一度。
        draw_line(&mut s, &mut doc, "100,0", "140,0");
        draw_line(&mut s, &mut doc, "100,0", "100,40");
        feed(&mut s, &mut doc, "F");
        click(&mut s, &mut doc, 130.0, 0.0);
        click(&mut s, &mut doc, 100.0, 30.0);
        enter(&mut s, &mut doc);

        let radii: Vec<f64> = doc
            .entities()
            .iter()
            .filter_map(|(_, e)| match &e.geom {
                cad_core::Geometry::Arc(a) => Some(a.radius),
                _ => None,
            })
            .collect();
        assert_eq!(radii.len(), 2, "角丸めが 2 か所");
        assert!(
            radii.iter().all(|r| eq_len(*r, 5.0)),
            "前に指定した半径が残る: {radii:?}"
        );
    }

    /// FILLET の Undo が線分 2 本の状態に戻すこと。
    #[test]
    fn fillet_undo_restores_both_lines_and_removes_the_arc() {
        let (mut s, mut doc) = setup();
        draw_line(&mut s, &mut doc, "0,0", "10,0");
        draw_line(&mut s, &mut doc, "0,0", "0,10");
        let before = lines_sorted(&doc);

        feed(&mut s, &mut doc, "F");
        feed(&mut s, &mut doc, "R");
        feed(&mut s, &mut doc, "2");
        click(&mut s, &mut doc, 8.0, 0.0);
        click(&mut s, &mut doc, 0.0, 8.0);
        enter(&mut s, &mut doc);
        feed(&mut s, &mut doc, "U");

        assert_eq!(doc.entities().len(), 2, "円弧が消える");
        assert_eq!(lines_sorted(&doc), before, "線分が元の長さに戻る");
    }

    /// 面取りは、2 本を縮めて間に線分を 1 本入れること。
    #[test]
    fn chamfer_shortens_both_lines_and_inserts_a_line() {
        let (mut s, mut doc) = setup();
        draw_line(&mut s, &mut doc, "0,0", "10,0");
        draw_line(&mut s, &mut doc, "0,0", "0,10");

        feed(&mut s, &mut doc, "CHA");
        feed(&mut s, &mut doc, "D"); // 距離を指定
        feed(&mut s, &mut doc, "3"); // 1 本目
        feed(&mut s, &mut doc, "3"); // 2 本目
        click(&mut s, &mut doc, 8.0, 0.0);
        click(&mut s, &mut doc, 0.0, 8.0);
        enter(&mut s, &mut doc);

        assert_eq!(doc.entities().len(), 3, "線分 2 本 + 面取り 1 本");
        assert!(
            type_names(&doc).iter().all(|n| *n == "LINE"),
            "円弧はできない: {:?}",
            type_names(&doc)
        );
        // (3, 0) と (0, 3) を結ぶ線分ができているはず。
        let face = lines_sorted(&doc)
            .into_iter()
            .find(|l| eq_len(l.a.x + l.a.y, 3.0) && eq_len(l.b.x + l.b.y, 3.0));
        assert!(face.is_some(), "面取りの線分が見つからない");
    }

    /// 距離を非対称にすると、それぞれの線分が別々の量だけ縮むこと。
    #[test]
    fn chamfer_honours_asymmetric_distances() {
        let (mut s, mut doc) = setup();
        draw_line(&mut s, &mut doc, "0,0", "10,0");
        draw_line(&mut s, &mut doc, "0,0", "0,10");

        feed(&mut s, &mut doc, "CHA");
        feed(&mut s, &mut doc, "D");
        feed(&mut s, &mut doc, "2"); // 1 本目（横線）
        feed(&mut s, &mut doc, "4"); // 2 本目（縦線）
        click(&mut s, &mut doc, 8.0, 0.0);
        click(&mut s, &mut doc, 0.0, 8.0);
        enter(&mut s, &mut doc);

        let face = lines_sorted(&doc)
            .into_iter()
            .find(|l| !eq_len(l.a.x, l.b.x) && !eq_len(l.a.y, l.b.y))
            .expect("面取りの線分があるはず");
        // 横線側で 2、縦線側で 4 の位置を結ぶ。
        let (on_x, on_y) = if eq_len(face.a.y, 0.0) {
            (face.a, face.b)
        } else {
            (face.b, face.a)
        };
        assert!(eq_len(on_x.x, 2.0), "横線は 2 縮む: {}", on_x.x);
        assert!(eq_len(on_y.y, 4.0), "縦線は 4 縮む: {}", on_y.y);
    }

    /// 交わらない 2 本を指定したらエラーになり、図面は変わらないこと。
    #[test]
    fn chamfer_on_parallel_lines_reports_an_error() {
        let (mut s, mut doc) = setup();
        draw_line(&mut s, &mut doc, "0,0", "10,0");
        draw_line(&mut s, &mut doc, "0,5", "10,5");

        feed(&mut s, &mut doc, "CHA");
        feed(&mut s, &mut doc, "D");
        feed(&mut s, &mut doc, "1");
        feed(&mut s, &mut doc, "1");
        click(&mut s, &mut doc, 5.0, 0.0);
        click(&mut s, &mut doc, 5.0, 5.0);

        assert_eq!(doc.entities().len(), 2, "図面は変わらない");
        assert!(s.cmdline.history().any(|l| l.kind == LineKind::Error));
    }

    /// 同じ線分を 2 回クリックしたら断られること。
    #[test]
    fn fillet_rejects_the_same_line_twice() {
        let (mut s, mut doc) = setup();
        draw_line(&mut s, &mut doc, "0,0", "10,0");
        draw_line(&mut s, &mut doc, "0,0", "0,10");

        feed(&mut s, &mut doc, "F");
        click(&mut s, &mut doc, 8.0, 0.0);
        click(&mut s, &mut doc, 4.0, 0.0); // 同じ線分

        assert_eq!(doc.entities().len(), 2, "図面は変わらない");
        assert!(s
            .cmdline
            .history()
            .any(|l| l.text.contains("別の線をクリック")));
    }

    // ---- コンポーネント ---------------------------------------------------

    /// 線分 2 本を引いて、両方を選択した状態を作る。
    fn setup_two_lines_selected() -> (Session, Document) {
        let (mut s, mut doc) = setup();
        draw_line(&mut s, &mut doc, "0,0", "10,0");
        draw_line(&mut s, &mut doc, "0,5", "10,5");
        for id in doc.entities().ids().collect::<Vec<_>>() {
            s.selection.insert(id);
        }
        (s, doc)
    }

    /// 図面内のインスタンスの数。
    fn instance_count(doc: &Document) -> usize {
        doc.entities()
            .iter()
            .filter(|(_, e)| matches!(e.geom, cad_core::Geometry::Instance(_)))
            .count()
    }

    /// **`COMPONENT` は選択をその場でインスタンスに置き換えること。**
    ///
    /// AutoCAD の `BLOCK` は選択を消すだけで画面から図形が無くなる。
    /// Figma と同じく置き換える形にしたことの確認。
    #[test]
    fn component_replaces_the_selection_with_one_instance() {
        let (mut s, mut doc) = setup_two_lines_selected();

        // 選択が既にあるので、`B` の直後に `SelectionReady` が届いて基点待ちになる
        // （`Session::start_tool` の `wants_selection` の分岐）。
        feed(&mut s, &mut doc, "B");
        feed(&mut s, &mut doc, "0,0"); // 基点
        feed(&mut s, &mut doc, "枠"); // 名前

        assert_eq!(doc.definitions().len(), 1, "定義ができる");
        assert!(doc.definitions().by_name("枠").is_some());
        assert_eq!(
            doc.entities().len(),
            1,
            "線分 2 本がインスタンス 1 つに置き換わる"
        );
        assert_eq!(instance_count(&doc), 1);
        let def = doc.definitions().by_name("枠").expect("あるはず");
        assert_eq!(
            doc.definitions().get(def).expect("引ける").entities.len(),
            2,
            "定義の中身は線分 2 本"
        );
    }

    /// 名前を省略すると既定名が付くこと。
    #[test]
    fn component_uses_a_default_name_on_enter() {
        let (mut s, mut doc) = setup_two_lines_selected();

        feed(&mut s, &mut doc, "B");
        feed(&mut s, &mut doc, "0,0");
        enter(&mut s, &mut doc); // 既定名

        assert!(
            doc.definitions().by_name("コンポーネント1").is_some(),
            "既定名が付く。実際: {:?}",
            doc.definitions()
                .iter()
                .map(|(_, d)| d.name.clone())
                .collect::<Vec<_>>()
        );
    }

    /// **`COMPONENT` の Undo が 1 回で戻ること。**
    ///
    /// 定義作成・選択削除・配置の 3 コマンドを `MacroCommand` で 1 手にまとめている。
    /// 別々に積むと Undo が 3 回必要になり「1 操作 = 1 Undo」が崩れる。
    #[test]
    fn component_undoes_in_a_single_step() {
        let (mut s, mut doc) = setup_two_lines_selected();
        feed(&mut s, &mut doc, "B");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "枠");

        feed(&mut s, &mut doc, "U");

        assert_eq!(doc.entities().len(), 2, "線分 2 本が戻る");
        assert_eq!(instance_count(&doc), 0);
        assert_eq!(doc.definitions().len(), 0, "定義も消える");
    }

    /// 同名のコンポーネントを断ること。
    #[test]
    fn component_rejects_a_duplicate_name() {
        let (mut s, mut doc) = setup_two_lines_selected();
        feed(&mut s, &mut doc, "B");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "枠");

        // もう一度、線分を引いて同じ名前で作ろうとする。
        draw_line(&mut s, &mut doc, "0,20", "10,20");
        let id = doc.entities().ids().last().expect("あるはず");
        s.selection.clear();
        s.selection.insert(id);

        feed(&mut s, &mut doc, "B");
        feed(&mut s, &mut doc, "0,20");
        feed(&mut s, &mut doc, "枠");

        assert_eq!(doc.definitions().len(), 1, "定義は増えない");
        assert!(s.cmdline.history().any(|l| l.text.contains("既にあります")));
    }

    /// `INSERT` で配置でき、回転と倍率が効くこと。
    #[test]
    fn insert_places_a_second_instance_with_rotation_and_scale() {
        let (mut s, mut doc) = setup_two_lines_selected();
        feed(&mut s, &mut doc, "B");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "枠");
        assert_eq!(instance_count(&doc), 1);

        feed(&mut s, &mut doc, "I");
        feed(&mut s, &mut doc, "枠");
        feed(&mut s, &mut doc, "100,0"); // 位置
        feed(&mut s, &mut doc, "90"); // 回転（度）
        feed(&mut s, &mut doc, "2"); // 倍率

        assert_eq!(instance_count(&doc), 2, "2 つ目が置かれる");
        let placed = doc
            .entities()
            .iter()
            .filter_map(|(_, e)| match &e.geom {
                cad_core::Geometry::Instance(i) => Some(i.placement),
                _ => None,
            })
            .last()
            .expect("あるはず");
        assert!(eq_len(placed.origin.x, 100.0));
        assert!(
            eq_len(placed.rotation, std::f64::consts::FRAC_PI_2),
            "度で入力した 90 がラジアンになる: {}",
            placed.rotation
        );
        assert!(eq_len(placed.scale, 2.0));
        assert!(!placed.flipped);
    }

    /// `INSERT` の回転と倍率は Enter で既定値になること。
    #[test]
    fn insert_defaults_rotation_to_zero_and_scale_to_one() {
        let (mut s, mut doc) = setup_two_lines_selected();
        feed(&mut s, &mut doc, "B");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "枠");

        feed(&mut s, &mut doc, "I");
        feed(&mut s, &mut doc, "枠");
        feed(&mut s, &mut doc, "50,50");
        enter(&mut s, &mut doc); // 回転 0
        enter(&mut s, &mut doc); // 倍率 1

        let placed = doc
            .entities()
            .iter()
            .filter_map(|(_, e)| match &e.geom {
                cad_core::Geometry::Instance(i) => Some(i.placement),
                _ => None,
            })
            .last()
            .expect("あるはず");
        assert!(eq_len(placed.rotation, 0.0));
        assert!(eq_len(placed.scale, 1.0));
    }

    /// 存在しないコンポーネント名を断り、あるものを案内すること。
    #[test]
    fn insert_reports_the_available_component_names() {
        let (mut s, mut doc) = setup_two_lines_selected();
        feed(&mut s, &mut doc, "B");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "枠");

        feed(&mut s, &mut doc, "I");
        feed(&mut s, &mut doc, "ない名前");

        assert!(
            s.cmdline.history().any(|l| l.text.contains("枠")),
            "あるコンポーネント名を案内する"
        );
        assert!(s.has_active_tool(), "断られてもコマンドは続く");
    }

    /// 倍率 0 と負値を断ること（反転は MIRROR）。
    #[test]
    fn insert_rejects_zero_and_negative_scale() {
        let (mut s, mut doc) = setup_two_lines_selected();
        feed(&mut s, &mut doc, "B");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "枠");
        let before = instance_count(&doc);

        for bad in ["0", "-2"] {
            feed(&mut s, &mut doc, "I");
            feed(&mut s, &mut doc, "枠");
            feed(&mut s, &mut doc, "10,10");
            enter(&mut s, &mut doc); // 回転は 0
            feed(&mut s, &mut doc, bad);

            assert_eq!(instance_count(&doc), before, "倍率 {bad} では置かれない");
            assert!(s.has_active_tool(), "断られてもコマンドは続く");
            // **Reject 後もツールは生きている。** 中断しないと次の入力が
            // このツールに食われる。
            s.cancel();
        }
        assert!(s.cmdline.history().any(|l| l.kind == LineKind::Error));
    }

    /// **`REDEFINE` で定義を差し替えると全インスタンスが変わること。**
    ///
    /// これが「ブロックの再定義」の中核。
    #[test]
    fn redefine_updates_every_instance() {
        let (mut s, mut doc) = setup_two_lines_selected();
        feed(&mut s, &mut doc, "B");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "枠");

        // 2 つ目を配置。
        feed(&mut s, &mut doc, "I");
        feed(&mut s, &mut doc, "枠");
        feed(&mut s, &mut doc, "100,0");
        enter(&mut s, &mut doc);
        enter(&mut s, &mut doc);
        assert_eq!(instance_count(&doc), 2);

        let def = doc.definitions().by_name("枠").expect("あるはず");
        assert_eq!(
            doc.definitions().get(def).expect("引ける").entities.len(),
            2
        );

        // 新しい中身（円 1 つ）を描いて選び、定義を差し替える。
        feed(&mut s, &mut doc, "C");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "3");
        let circle = doc.entities().ids().last().expect("あるはず");
        s.selection.clear();
        s.selection.insert(circle);

        feed(&mut s, &mut doc, "RD");
        feed(&mut s, &mut doc, "0,0"); // 基点
        feed(&mut s, &mut doc, "枠"); // 差し替え先

        let def = doc.definitions().by_name("枠").expect("あるはず");
        assert_eq!(
            doc.definitions().get(def).expect("引ける").entities.len(),
            1,
            "定義の中身が円 1 つになる"
        );
        assert_eq!(
            instance_count(&doc),
            2,
            "**インスタンスは 2 つのまま**（触っていない）"
        );

        // 解決結果が円になっていること = 両方のインスタンスに反映されている。
        for (_, e) in doc.entities().iter() {
            let cad_core::Geometry::Instance(i) = &e.geom else {
                continue;
            };
            let parts = cad_core::component::resolve(i, doc.definitions());
            assert_eq!(parts.len(), 1, "中身は 1 つ");
            assert!(
                matches!(parts[0], cad_core::Geometry::Circle(_)),
                "円に変わっている: {:?}",
                parts[0]
            );
        }
    }

    /// 差し替え先のコンポーネント自身を中身にしようとしたら断ること（循環）。
    #[test]
    fn redefine_rejects_a_self_reference() {
        let (mut s, mut doc) = setup_two_lines_selected();
        feed(&mut s, &mut doc, "B");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "枠");

        // 置き換わったインスタンス自身を選んで、同じ定義へ差し替えようとする。
        let inst = doc.entities().ids().next().expect("あるはず");
        s.selection.clear();
        s.selection.insert(inst);

        feed(&mut s, &mut doc, "RD");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "枠");

        let def = doc.definitions().by_name("枠").expect("あるはず");
        assert_eq!(
            doc.definitions().get(def).expect("引ける").entities.len(),
            2,
            "定義は変わらない"
        );
        assert!(s.cmdline.history().any(|l| l.kind == LineKind::Error));
    }

    /// **`EXPLODE` でインスタンスが中身へ戻ること。**
    #[test]
    fn explode_expands_a_component_instance() {
        let (mut s, mut doc) = setup_two_lines_selected();
        feed(&mut s, &mut doc, "B");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "枠");
        assert_eq!(doc.entities().len(), 1);

        let inst = doc.entities().ids().next().expect("あるはず");
        s.selection.clear();
        s.selection.insert(inst);
        feed(&mut s, &mut doc, "X");
        enter(&mut s, &mut doc);

        assert_eq!(doc.entities().len(), 2, "線分 2 本に戻る");
        assert_eq!(instance_count(&doc), 0);
        assert_eq!(doc.definitions().len(), 1, "定義は残る");
    }

    /// インスタンスに MOVE / ROTATE / MIRROR が効くこと。
    #[test]
    fn transforms_apply_to_an_instance() {
        let (mut s, mut doc) = setup_two_lines_selected();
        feed(&mut s, &mut doc, "B");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "枠");

        let inst = doc.entities().ids().next().expect("あるはず");
        let placement_of = |d: &Document| {
            d.entities()
                .iter()
                .filter_map(|(_, e)| match &e.geom {
                    cad_core::Geometry::Instance(i) => Some(i.placement),
                    _ => None,
                })
                .next()
                .expect("インスタンスがあるはず")
        };

        // MOVE
        s.selection.clear();
        s.selection.insert(inst);
        feed(&mut s, &mut doc, "M");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "10,20");
        let pl = placement_of(&doc);
        assert!(
            eq_len(pl.origin.x, 10.0) && eq_len(pl.origin.y, 20.0),
            "{pl:?}"
        );

        // ROTATE 90 度
        let inst = doc.entities().ids().next().expect("あるはず");
        s.selection.clear();
        s.selection.insert(inst);
        feed(&mut s, &mut doc, "RO");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "90");
        let pl = placement_of(&doc);
        assert!(
            eq_len(pl.rotation, std::f64::consts::FRAC_PI_2),
            "回転が配置へ合成される: {}",
            pl.rotation
        );

        // MIRROR（既定で元を残すので、反転したものが 1 つ増える）
        let inst = doc.entities().ids().next().expect("あるはず");
        s.selection.clear();
        s.selection.insert(inst);
        feed(&mut s, &mut doc, "MI");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "0,1");
        enter(&mut s, &mut doc); // 既定 = 元を残す
        assert_eq!(instance_count(&doc), 2, "鏡像が増える");
        assert!(
            doc.entities().iter().any(|(_, e)| matches!(
                &e.geom,
                cad_core::Geometry::Instance(i) if i.placement.flipped
            )),
            "**反転フラグが立ったインスタンスができる**"
        );
    }

    /// インスタンスをクリックで選択できること（`dist_to` が中身へ届いている）。
    #[test]
    fn an_instance_can_be_picked_by_clicking_its_contents() {
        let (mut s, mut doc) = setup_two_lines_selected();
        feed(&mut s, &mut doc, "B");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "枠");
        s.selection.clear();

        // 定義の中身の線分（0,0)-(10,0) の上をクリックする。
        click(&mut s, &mut doc, 5.0, 0.0);
        assert_eq!(s.selection.len(), 1, "インスタンスが選ばれる");
    }

    /// ZOOM EXTENTS がインスタンスの範囲を含むこと。
    #[test]
    fn the_drawing_bbox_covers_instances() {
        let (mut s, mut doc) = setup_two_lines_selected();
        feed(&mut s, &mut doc, "B");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "枠");

        // 遠くにもう 1 つ置く。
        feed(&mut s, &mut doc, "I");
        feed(&mut s, &mut doc, "枠");
        feed(&mut s, &mut doc, "1000,0");
        enter(&mut s, &mut doc);
        enter(&mut s, &mut doc);

        let b = doc.bbox();
        assert!(!b.is_empty(), "範囲が空でない");
        assert!(
            b.max.x >= 1000.0,
            "遠くのインスタンスが含まれる: max.x = {}",
            b.max.x
        );
    }

    // ---- ラバーバンド（確定前のプレビュー） -------------------------------
    //
    // 2026-08-13 に「MOVE で確定前のプレビューが出ない」との報告を受けて追加。
    // 描画そのものは目で見るしかないが、**`Session::preview` が図形を返すか**は
    // ここで固定できる。返ってさえいれば、あとは描画経路の問題に絞り込める。

    /// 線分 1 本を選択した状態を作る。
    fn setup_one_line_selected() -> (Session, Document) {
        let (mut s, mut doc) = setup();
        draw_line(&mut s, &mut doc, "0,0", "10,0");
        let id = doc.entities().ids().next().expect("あるはず");
        s.selection.insert(id);
        (s, doc)
    }

    /// **MOVE の基点を指定したあと、プレビューが返ること。**
    #[test]
    fn move_returns_a_preview_after_the_base_point() {
        let (mut s, mut doc) = setup_one_line_selected();

        feed(&mut s, &mut doc, "M");
        feed(&mut s, &mut doc, "0,0"); // 基点

        let preview = s.preview(Some(Point2::new(5.0, 5.0)), &doc);
        assert_eq!(preview.len(), 1, "選択 1 件ぶんのラバーバンドが返る");
        let cad_core::Geometry::Line(l) = &preview[0] else {
            panic!("線分のはず: {:?}", preview[0]);
        };
        assert!(
            eq_len(l.a.x, 5.0) && eq_len(l.a.y, 5.0),
            "カーソルまで動く: {:?}",
            l.a
        );
    }

    /// 基点を指定する前はプレビューが空であること（動かす量が決まらない）。
    #[test]
    fn move_has_no_preview_before_the_base_point() {
        let (mut s, mut doc) = setup_one_line_selected();
        feed(&mut s, &mut doc, "M");
        assert!(s.preview(Some(Point2::new(5.0, 5.0)), &doc).is_empty());
    }

    /// カーソルが画面外なら空であること。
    #[test]
    fn no_preview_without_a_cursor() {
        let (mut s, mut doc) = setup_one_line_selected();
        feed(&mut s, &mut doc, "M");
        feed(&mut s, &mut doc, "0,0");
        assert!(s.preview(None, &doc).is_empty());
    }

    /// COPY / STRETCH / ROTATE / SCALE でもプレビューが返ること。
    #[test]
    fn transform_tools_return_a_preview() {
        for (cmd, steps) in [
            ("CO", vec!["0,0"]),
            ("S", vec!["0,0"]),
            ("RO", vec!["0,0"]),
            ("SC", vec!["0,0"]),
        ] {
            let (mut s, mut doc) = setup_one_line_selected();
            feed(&mut s, &mut doc, cmd);
            for step in &steps {
                feed(&mut s, &mut doc, step);
            }
            assert!(
                !s.preview(Some(Point2::new(5.0, 5.0)), &doc).is_empty(),
                "{cmd} でプレビューが返らない"
            );
        }
    }

    /// 作図コマンドでもプレビューが返ること。
    #[test]
    fn draw_tools_return_a_preview() {
        for (cmd, steps) in [
            ("L", vec!["0,0"]),
            ("C", vec!["0,0"]),
            ("REC", vec!["0,0"]),
            ("PL", vec!["0,0"]),
        ] {
            let (mut s, mut doc) = setup();
            feed(&mut s, &mut doc, cmd);
            for step in &steps {
                feed(&mut s, &mut doc, step);
            }
            assert!(
                !s.preview(Some(Point2::new(5.0, 5.0)), &doc).is_empty(),
                "{cmd} でプレビューが返らない"
            );
        }
    }

    /// **クリックで基点を置いた場合もプレビューが返ること。**
    ///
    /// 実際の操作はクリックなので、文字入力とは別に経路を押さえる
    /// （`handle_click` は `wants_entity` の分岐を通るため、文字入力と経路が違う）。
    #[test]
    fn move_returns_a_preview_when_the_base_point_is_clicked() {
        let (mut s, mut doc) = setup_one_line_selected();

        feed(&mut s, &mut doc, "M");
        click(&mut s, &mut doc, 0.0, 0.0); // 基点をクリックで置く

        let preview = s.preview(Some(Point2::new(5.0, 5.0)), &doc);
        assert_eq!(preview.len(), 1, "クリック経路でもラバーバンドが返る");
    }

    /// **オブジェクト選択を待っている間はプレビューを出さないこと。**
    ///
    /// 選択中にラバーバンドが出ると邪魔になる。
    #[test]
    fn no_preview_while_awaiting_selection() {
        let (mut s, mut doc) = setup();
        draw_line(&mut s, &mut doc, "0,0", "10,0");
        // 選択せずに MOVE を始めると、選択待ちになる。
        feed(&mut s, &mut doc, "M");
        assert!(s.preview(Some(Point2::new(5.0, 5.0)), &doc).is_empty());
    }

    // ---- パラメータ（段階 2） ---------------------------------------------
    //
    // **コマンドラインだけで一通り試せること**を固定する。
    // パラメータパネル（段階 3）が入るまでの唯一の入口なので、
    // ここが動かないと段階 2 は使えない。

    /// 線分 1 本のコンポーネント「窓」を作り、インスタンス 1 つが置かれた状態にする。
    fn setup_component() -> (Session, Document) {
        let (mut s, mut doc) = setup();
        draw_line(&mut s, &mut doc, "0,0", "10,0");
        let id = doc.entities().ids().next().expect("あるはず");
        s.selection.insert(id);

        feed(&mut s, &mut doc, "B");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "窓");
        (s, doc)
    }

    /// 解決された線分の終点 X。
    fn resolved_end_x(doc: &Document) -> f64 {
        let (_, e) = doc
            .entities()
            .iter()
            .find(|(_, e)| matches!(e.geom, cad_core::Geometry::Instance(_)))
            .expect("インスタンスがあるはず");
        let cad_core::Geometry::Instance(i) = &e.geom else {
            panic!()
        };
        match &cad_core::component::resolve(i, doc.definitions())[0] {
            cad_core::Geometry::Line(l) => l.b.x,
            other => panic!("線分のはず: {other:?}"),
        }
    }

    /// **`PARAM` → `BIND` → `PSET` の一連が動くこと。**
    ///
    /// これが段階 2 の受け入れ基準そのもの。
    #[test]
    fn param_bind_and_pset_drive_the_geometry() {
        let (mut s, mut doc) = setup_component();

        // パラメータを宣言する。
        feed(&mut s, &mut doc, "PA");
        feed(&mut s, &mut doc, "窓");
        feed(&mut s, &mut doc, "幅");
        feed(&mut s, &mut doc, "900");
        let def = doc.definitions().by_name("窓").expect("あるはず");
        assert_eq!(
            doc.definitions().get(def).expect("引ける").params.len(),
            1,
            "パラメータが宣言される"
        );

        // 線分の終点 X に束縛する。
        feed(&mut s, &mut doc, "BI");
        feed(&mut s, &mut doc, "窓");
        feed(&mut s, &mut doc, "0"); // 要素番号
        feed(&mut s, &mut doc, "終点X"); // スロット
        feed(&mut s, &mut doc, "幅"); // 式
        assert_eq!(
            doc.definitions().get(def).expect("引ける").bindings.len(),
            1,
            "束縛ができる"
        );
        assert!(eq_len(resolved_end_x(&doc), 900.0), "既定値が効く");

        // インスタンスのパラメータを変える。
        let inst = doc.entities().ids().next().expect("あるはず");
        let _ = inst;
        feed(&mut s, &mut doc, "PS");
        click(&mut s, &mut doc, 5.0, 0.0); // インスタンスをクリック
        feed(&mut s, &mut doc, "幅");
        feed(&mut s, &mut doc, "1800");
        assert!(eq_len(resolved_end_x(&doc), 1800.0), "上書きが効く");

        // リセットで既定値へ戻る。
        feed(&mut s, &mut doc, "PS");
        click(&mut s, &mut doc, 5.0, 0.0);
        feed(&mut s, &mut doc, "幅");
        feed(&mut s, &mut doc, "R");
        assert!(eq_len(resolved_end_x(&doc), 900.0), "リセットで既定値へ");
    }

    /// **式が書けること。** 値の入力にも式が使える。
    #[test]
    fn expressions_can_be_used_for_values() {
        let (mut s, mut doc) = setup_component();
        feed(&mut s, &mut doc, "PA");
        feed(&mut s, &mut doc, "窓");
        feed(&mut s, &mut doc, "幅");
        feed(&mut s, &mut doc, "900");

        feed(&mut s, &mut doc, "BI");
        feed(&mut s, &mut doc, "窓");
        feed(&mut s, &mut doc, "0");
        feed(&mut s, &mut doc, "終点X");
        feed(&mut s, &mut doc, "幅 * 2 + 10"); // 式を束縛
        assert!(eq_len(resolved_end_x(&doc), 1810.0), "900*2+10");

        // 値の入力にも式が使える。
        feed(&mut s, &mut doc, "PS");
        click(&mut s, &mut doc, 5.0, 0.0);
        feed(&mut s, &mut doc, "幅");
        feed(&mut s, &mut doc, "100 * 3");
        assert!(eq_len(resolved_end_x(&doc), 610.0), "300*2+10");
    }

    /// 真偽のパラメータと条件式で形が切り替わること。
    #[test]
    fn a_boolean_parameter_switches_the_shape() {
        let (mut s, mut doc) = setup_component();
        for (name, default) in [("幅", "900"), ("両開き", "偽")] {
            feed(&mut s, &mut doc, "PA");
            feed(&mut s, &mut doc, "窓");
            feed(&mut s, &mut doc, name);
            feed(&mut s, &mut doc, default);
        }

        feed(&mut s, &mut doc, "BI");
        feed(&mut s, &mut doc, "窓");
        feed(&mut s, &mut doc, "0");
        feed(&mut s, &mut doc, "終点X");
        feed(&mut s, &mut doc, "if 両開き then 幅 / 2 else 幅");
        assert!(eq_len(resolved_end_x(&doc), 900.0));

        feed(&mut s, &mut doc, "PS");
        click(&mut s, &mut doc, 5.0, 0.0);
        feed(&mut s, &mut doc, "両開き");
        feed(&mut s, &mut doc, "真");
        assert!(eq_len(resolved_end_x(&doc), 450.0), "条件で切り替わる");
    }

    /// 選択肢のパラメータが宣言でき、候補外を断ること。
    #[test]
    fn a_choice_parameter_only_accepts_its_options() {
        let (mut s, mut doc) = setup_component();
        feed(&mut s, &mut doc, "PA");
        feed(&mut s, &mut doc, "窓");
        feed(&mut s, &mut doc, "種別");
        feed(&mut s, &mut doc, "引違い|開き|FIX");

        let def = doc.definitions().by_name("窓").expect("あるはず");
        let decl = doc.definitions().get(def).expect("引ける").param("種別");
        assert!(decl.is_some(), "選択肢として宣言される");

        // 候補外は断られる。
        feed(&mut s, &mut doc, "PS");
        click(&mut s, &mut doc, 5.0, 0.0);
        feed(&mut s, &mut doc, "種別");
        feed(&mut s, &mut doc, "上げ下げ");
        assert!(s.cmdline.history().any(|l| l.kind == LineKind::Error));
        assert!(s.has_active_tool(), "断られてもコマンドは続く");
        s.cancel();

        // 候補内なら通る。
        feed(&mut s, &mut doc, "PS");
        click(&mut s, &mut doc, 5.0, 0.0);
        feed(&mut s, &mut doc, "種別");
        feed(&mut s, &mut doc, "開き");
        let inst = doc.entities().ids().next().expect("あるはず");
        let cad_core::Geometry::Instance(i) = &doc.entities().get(inst).expect("あるはず").geom
        else {
            panic!()
        };
        assert_eq!(
            i.overrides.get("種別"),
            Some(&cad_core::expr::Value::Choice("開き".to_owned()))
        );
    }

    /// **`BIND` が要素の一覧をプロンプトに出すこと。**
    ///
    /// 定義の中身は図面に出ていないので、番号を見られないと指せない。
    #[test]
    fn bind_lists_the_entities_in_its_prompt() {
        let (mut s, mut doc) = setup_component();
        feed(&mut s, &mut doc, "BI");
        feed(&mut s, &mut doc, "窓");

        let prompt = s.prompt();
        assert!(prompt.contains("0:"), "番号が出る: {prompt}");
        assert!(prompt.contains("LINE"), "種別が出る: {prompt}");
    }

    /// `BIND` がスロットの一覧を出すこと。
    #[test]
    fn bind_lists_the_available_slots() {
        let (mut s, mut doc) = setup_component();
        feed(&mut s, &mut doc, "BI");
        feed(&mut s, &mut doc, "窓");
        feed(&mut s, &mut doc, "0");

        let prompt = s.prompt();
        assert!(prompt.contains("終点X"), "線分のスロットが出る: {prompt}");
        assert!(!prompt.contains("半径"), "円のスロットは出ない: {prompt}");
    }

    /// **`PSET` がいまの値と上書き中の印を出すこと。**
    #[test]
    fn pset_shows_the_current_values_and_marks_overrides() {
        let (mut s, mut doc) = setup_component();
        feed(&mut s, &mut doc, "PA");
        feed(&mut s, &mut doc, "窓");
        feed(&mut s, &mut doc, "幅");
        feed(&mut s, &mut doc, "900");

        feed(&mut s, &mut doc, "PS");
        click(&mut s, &mut doc, 5.0, 0.0);
        let prompt = s.prompt();
        assert!(prompt.contains("幅 = 900"), "いまの値が出る: {prompt}");
        // 凡例の行（「＊ は上書き中」）は常にあるので、**値の行**だけを見る。
        assert!(
            !prompt.contains("＊幅"),
            "まだ上書きしていないので印は付かない: {prompt}"
        );
        s.cancel();

        // 上書きしてから見ると印が付く。
        feed(&mut s, &mut doc, "PS");
        click(&mut s, &mut doc, 5.0, 0.0);
        feed(&mut s, &mut doc, "幅");
        feed(&mut s, &mut doc, "1800");
        feed(&mut s, &mut doc, "PS");
        click(&mut s, &mut doc, 5.0, 0.0);
        let prompt = s.prompt();
        assert!(prompt.contains("＊幅"), "上書き中の印が付く: {prompt}");
    }

    /// 範囲外・型違いを断ること（コマンド層の検証がここまで届くこと）。
    #[test]
    fn pset_rejects_values_the_command_layer_refuses() {
        let (mut s, mut doc) = setup_component();
        feed(&mut s, &mut doc, "PA");
        feed(&mut s, &mut doc, "窓");
        feed(&mut s, &mut doc, "両開き");
        feed(&mut s, &mut doc, "偽");

        feed(&mut s, &mut doc, "PS");
        click(&mut s, &mut doc, 5.0, 0.0);
        feed(&mut s, &mut doc, "両開き");
        feed(&mut s, &mut doc, "900"); // 真偽に数値
        assert!(s.cmdline.history().any(|l| l.kind == LineKind::Error));
    }

    /// 存在しないコンポーネント名を断り、あるものを案内すること。
    #[test]
    fn param_reports_the_available_component_names() {
        let (mut s, mut doc) = setup_component();
        feed(&mut s, &mut doc, "PA");
        feed(&mut s, &mut doc, "ない名前");
        assert!(
            s.cmdline.history().any(|l| l.text.contains("窓")),
            "あるコンポーネント名を案内する"
        );
    }

    /// **束縛が参照しているパラメータを消せないこと**が UI まで届くこと。
    #[test]
    fn a_parameter_used_by_a_binding_cannot_be_redeclared_away() {
        let (mut s, mut doc) = setup_component();
        feed(&mut s, &mut doc, "PA");
        feed(&mut s, &mut doc, "窓");
        feed(&mut s, &mut doc, "幅");
        feed(&mut s, &mut doc, "900");
        feed(&mut s, &mut doc, "BI");
        feed(&mut s, &mut doc, "窓");
        feed(&mut s, &mut doc, "0");
        feed(&mut s, &mut doc, "終点X");
        feed(&mut s, &mut doc, "幅");

        // 「幅」を真偽に変えようとすると、束縛の式が数値でなくなる。
        feed(&mut s, &mut doc, "PA");
        feed(&mut s, &mut doc, "窓");
        feed(&mut s, &mut doc, "幅");
        feed(&mut s, &mut doc, "偽");
        assert!(s.cmdline.history().any(|l| l.kind == LineKind::Error));
    }

    /// パラメータの操作が Undo で戻ること。
    #[test]
    fn parameter_operations_undo() {
        let (mut s, mut doc) = setup_component();
        feed(&mut s, &mut doc, "PA");
        feed(&mut s, &mut doc, "窓");
        feed(&mut s, &mut doc, "幅");
        feed(&mut s, &mut doc, "900");
        let def = doc.definitions().by_name("窓").expect("あるはず");
        assert_eq!(doc.definitions().get(def).expect("引ける").params.len(), 1);

        feed(&mut s, &mut doc, "U");
        assert!(
            doc.definitions()
                .get(def)
                .expect("引ける")
                .params
                .is_empty(),
            "宣言が戻る"
        );
    }

    // ---- インプレース編集（段階 3） ----------------------------------------

    /// 線分 2 本のコンポーネント「窓」を作り、インスタンス 1 つが置かれた状態にする。
    fn setup_two_line_component() -> (Session, Document) {
        let (mut s, mut doc) = setup();
        draw_line(&mut s, &mut doc, "0,0", "10,0");
        draw_line(&mut s, &mut doc, "0,5", "10,5");
        for id in doc.entities().ids().collect::<Vec<_>>() {
            s.selection.insert(id);
        }
        feed(&mut s, &mut doc, "B");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "窓");
        s.selection.clear();
        (s, doc)
    }

    fn definition_len(doc: &Document) -> usize {
        let def = doc.definitions().by_name("窓").expect("あるはず");
        doc.definitions().get(def).expect("引ける").entities.len()
    }

    /// **編集に入ると中身が実エンティティになり、出ると戻ること。**
    #[test]
    fn editing_a_component_round_trips() {
        let (mut s, mut doc) = setup_two_line_component();
        assert_eq!(doc.entities().len(), 1, "インスタンス 1 つ");

        feed(&mut s, &mut doc, "BE");
        click(&mut s, &mut doc, 5.0, 0.0);
        assert!(s.editing().is_some(), "編集中になる");
        assert_eq!(doc.entities().len(), 2, "線分 2 本が出る");
        assert_eq!(instance_count(&doc), 0, "インスタンスは外れる");

        feed(&mut s, &mut doc, "BC");
        assert!(s.editing().is_none(), "編集が終わる");
        assert_eq!(doc.entities().len(), 1, "インスタンスへ戻る");
        assert_eq!(instance_count(&doc), 1);
        assert_eq!(definition_len(&doc), 2, "定義の中身は 2 本のまま");
    }

    /// **編集中に描いたものが定義に入ること。**
    #[test]
    fn entities_drawn_while_editing_join_the_definition() {
        let (mut s, mut doc) = setup_two_line_component();
        feed(&mut s, &mut doc, "BE");
        click(&mut s, &mut doc, 5.0, 0.0);

        // 編集中に 1 本描く。
        draw_line(&mut s, &mut doc, "0,10", "10,10");
        assert_eq!(doc.entities().len(), 3);

        feed(&mut s, &mut doc, "BC");
        assert_eq!(definition_len(&doc), 3, "描いた 1 本が定義に入る");
        assert_eq!(doc.entities().len(), 1);
    }

    /// **編集中に消したものが定義から外れること。**
    #[test]
    fn entities_deleted_while_editing_leave_the_definition() {
        let (mut s, mut doc) = setup_two_line_component();
        feed(&mut s, &mut doc, "BE");
        click(&mut s, &mut doc, 5.0, 0.0);

        let member = s.editing().expect("編集中").members(&doc).0[0];
        s.selection.insert(member);
        feed(&mut s, &mut doc, "E");

        feed(&mut s, &mut doc, "BC");
        assert_eq!(definition_len(&doc), 1, "1 本になる");
    }

    /// **全部消して出ようとしたら断ること。**
    ///
    /// 空の定義を作っても使い道が無い。編集は続けられる。
    #[test]
    fn exiting_with_nothing_left_is_refused() {
        let (mut s, mut doc) = setup_two_line_component();
        feed(&mut s, &mut doc, "BE");
        click(&mut s, &mut doc, 5.0, 0.0);

        for id in doc.entities().ids().collect::<Vec<_>>() {
            s.selection.insert(id);
        }
        feed(&mut s, &mut doc, "E");
        assert_eq!(doc.entities().len(), 0);

        feed(&mut s, &mut doc, "BC");
        assert!(s.editing().is_some(), "編集は続く");
        assert!(s.cmdline.history().any(|l| l.kind == LineKind::Error));
    }

    /// **編集の結果が全インスタンスに反映されること。**
    #[test]
    fn editing_updates_every_instance() {
        let (mut s, mut doc) = setup_two_line_component();
        // 2 つ目を配置する。
        feed(&mut s, &mut doc, "I");
        feed(&mut s, &mut doc, "窓");
        feed(&mut s, &mut doc, "100,0");
        enter(&mut s, &mut doc);
        enter(&mut s, &mut doc);
        assert_eq!(instance_count(&doc), 2);

        // 1 つ目を編集して 1 本消す。
        feed(&mut s, &mut doc, "BE");
        click(&mut s, &mut doc, 5.0, 0.0);
        // **編集対象から選ぶこと。** `ids().next()` だと、編集で 1 つ目の
        // スロットが空いたぶん、もう 1 つのインスタンスを拾ってしまう。
        let member = s.editing().expect("編集中").members(&doc).0[0];
        s.selection.insert(member);
        feed(&mut s, &mut doc, "E");
        feed(&mut s, &mut doc, "BC");

        assert_eq!(instance_count(&doc), 2, "インスタンスは 2 つのまま");
        // 両方とも中身が 1 本になっていること。
        for (_, e) in doc.entities().iter() {
            let cad_core::Geometry::Instance(i) = &e.geom else {
                continue;
            };
            assert_eq!(
                cad_core::component::resolve(i, doc.definitions()).len(),
                1,
                "**触っていない側も変わる**"
            );
        }
    }

    /// **束縛が編集を通しても残ること。**
    #[test]
    fn bindings_survive_in_place_editing() {
        let (mut s, mut doc) = setup_two_line_component();
        feed(&mut s, &mut doc, "PA");
        feed(&mut s, &mut doc, "窓");
        feed(&mut s, &mut doc, "幅");
        feed(&mut s, &mut doc, "900");
        feed(&mut s, &mut doc, "BI");
        feed(&mut s, &mut doc, "窓");
        feed(&mut s, &mut doc, "0");
        feed(&mut s, &mut doc, "終点X");
        feed(&mut s, &mut doc, "幅");

        let def = doc.definitions().by_name("窓").expect("あるはず");
        assert_eq!(
            doc.definitions().get(def).expect("引ける").bindings.len(),
            1
        );

        // 編集に入って、何もせず出る。
        feed(&mut s, &mut doc, "BE");
        click(&mut s, &mut doc, 5.0, 0.0);
        feed(&mut s, &mut doc, "BC");

        assert_eq!(
            doc.definitions().get(def).expect("引ける").bindings.len(),
            1,
            "束縛が残る"
        );
    }

    /// 編集中に、式の付いた線を切る。式の指す端を切ったら式は外れ、切った形のまま残る（ADR-0060）。
    /// 反対の端を切ったのなら、式は残る。
    #[test]
    fn trimming_a_bound_line_keeps_the_cut() {
        for (x, kept, bindings) in [(9.0, (0.0, 4.0), 0), (1.0, (4.0, 10.0), 1)] {
            let (mut s, mut doc) = setup_two_line_component();
            for word in ["PA", "窓", "幅", "10", "BI", "窓", "0", "終点X", "幅"] {
                feed(&mut s, &mut doc, word);
            }
            feed(&mut s, &mut doc, "BE");
            click(&mut s, &mut doc, 5.0, 0.0);
            draw_line(&mut s, &mut doc, "4,-1", "4,1");
            feed(&mut s, &mut doc, "TR");
            click(&mut s, &mut doc, x, 0.0);
            enter(&mut s, &mut doc);
            feed(&mut s, &mut doc, "BC");
            assert!(s.editing().is_none(), "前提: 終えられた");

            let def = doc.definitions().by_name("窓").expect("あるはず");
            let def = doc.definitions().get(def).expect("引ける");
            let flat = def.entities.iter().filter_map(|e| match &e.geom {
                Geometry::Line(l) if l.a.y == 0.0 && l.b.y == 0.0 => Some((l.a.x, l.b.x)),
                _ => None,
            });
            assert_eq!(flat.collect::<Vec<_>>(), [kept], "{x} を切った");
            assert_eq!(def.bindings.len(), bindings, "{x} を切った");
        }
    }

    /// 編集中に、式で決まっている端は伸ばせない。伸ばしても、終えたときに式の値へ戻る（ADR-0060）。反対の端は伸ばせる。
    #[test]
    fn a_bound_end_refuses_to_grow() {
        for (x, grown) in [(9.0, (0.0, 10.0)), (1.0, (-5.0, 10.0))] {
            let (mut s, mut doc) = setup_two_line_component();
            for word in ["PA", "窓", "幅", "10", "BI", "窓", "0", "終点X", "幅"] {
                feed(&mut s, &mut doc, word);
            }
            feed(&mut s, &mut doc, "BE");
            click(&mut s, &mut doc, 5.0, 0.0);
            draw_line(&mut s, &mut doc, "-5,-1", "-5,1");
            draw_line(&mut s, &mut doc, "15,-1", "15,1");
            feed(&mut s, &mut doc, "EX");
            let target = s.click_target(
                Point2::new(x, 0.0),
                0.5,
                false,
                &doc,
                &mut selection::ScanAll,
            );
            let shown = s.entity_preview(&target, &doc, &mut Boundaries::default());
            click(&mut s, &mut doc, x, 0.0);
            let bound = "この端は式で決まっているので、伸ばせません";
            let is_told = s.cmdline.history().any(|l| l.text.contains(bound));
            assert_eq!(is_told, x > 5.0, "{x}");
            assert_eq!(shown.err().as_deref(), is_told.then_some(bound), "{x}");

            enter(&mut s, &mut doc);
            feed(&mut s, &mut doc, "BC");
            assert!(s.editing().is_none(), "前提: 終えられた");
            let def = doc.definitions().by_name("窓").expect("あるはず");
            let def = doc.definitions().get(def).expect("引ける");
            let flat = def.entities.iter().filter_map(|e| match &e.geom {
                Geometry::Line(l) if l.a.y == 0.0 && l.b.y == 0.0 => Some((l.a.x, l.b.x)),
                _ => None,
            });
            assert_eq!(flat.collect::<Vec<_>>(), [grown], "{x} を伸ばした");
            assert_eq!(def.bindings.len(), 1, "{x}");
        }
    }

    /// インスタンス以外をクリックしたら断ること。
    #[test]
    fn editing_a_plain_entity_is_refused() {
        let (mut s, mut doc) = setup_two_line_component();
        draw_line(&mut s, &mut doc, "0,50", "10,50");

        feed(&mut s, &mut doc, "BE");
        click(&mut s, &mut doc, 5.0, 50.0);
        assert!(s.editing().is_none(), "編集に入らない");
        assert!(s.cmdline.history().any(|l| l.kind == LineKind::Error));
    }

    /// 編集していないのに `ENDCOMP` を打ったら案内すること。
    #[test]
    fn ending_without_editing_is_reported() {
        let (mut s, mut doc) = setup_two_line_component();
        feed(&mut s, &mut doc, "BC");
        assert!(s
            .cmdline
            .history()
            .any(|l| l.text.contains("編集していません")));
    }

    /// **編集中に「編集外」を判定できること**（描画で淡くするのに使う）。
    #[test]
    fn the_edit_session_knows_what_is_inside() {
        let (mut s, mut doc) = setup_two_line_component();
        // 編集の外に 1 本描いておく。
        draw_line(&mut s, &mut doc, "0,50", "10,50");
        let outside = doc.entities().ids().last().expect("あるはず");

        feed(&mut s, &mut doc, "BE");
        click(&mut s, &mut doc, 5.0, 0.0);
        let session = s.editing().expect("編集中");

        assert!(!session.contains(outside), "外側は編集対象ではない");
        let (members, _) = session.members(&doc);
        assert_eq!(members.len(), 2, "編集対象は定義の中身だけ");
        assert!(!members.contains(&outside));
    }

    /// 編集の出入りが Undo で戻ること。
    #[test]
    fn in_place_editing_undoes() {
        let (mut s, mut doc) = setup_two_line_component();
        feed(&mut s, &mut doc, "BE");
        click(&mut s, &mut doc, 5.0, 0.0);
        for text in ["L", "0,8", "10,8"] {
            feed(&mut s, &mut doc, text);
        }
        enter(&mut s, &mut doc);
        feed(&mut s, &mut doc, "BC");
        assert_eq!(instance_count(&doc), 1);

        // 出るのを取り消す → 編集中の要素が戻る。
        feed(&mut s, &mut doc, "U");
        assert_eq!(doc.entities().len(), 3, "線分 3 本へ戻る");
        feed(&mut s, &mut doc, "U");
        assert_eq!(doc.entities().len(), 2, "描いた線を取り消した");
        // 入るのを取り消す → インスタンスへ戻る。
        feed(&mut s, &mut doc, "U");
        assert_eq!(instance_count(&doc), 1);
    }

    // ---- BIND のクリック操作（Issue #15） ----------------------------------

    /// **編集中に図形をクリックして束縛できること。**
    ///
    /// 要素番号もスロット名も打たない。番号でパラメータを選ぶところまで
    /// **すべて ASCII** なので日本語入力を通さない。
    #[test]
    fn bind_by_clicking_while_editing() {
        let (mut s, mut doc) = setup_two_line_component();
        feed(&mut s, &mut doc, "PA");
        feed(&mut s, &mut doc, "窓");
        feed(&mut s, &mut doc, "幅");
        feed(&mut s, &mut doc, "900");

        // 編集に入る。
        feed(&mut s, &mut doc, "BE");
        click(&mut s, &mut doc, 5.0, 0.0);
        assert!(s.editing().is_some());

        // 線分の終点あたりをクリック → X を選ぶ → パラメータを番号で選ぶ。
        feed(&mut s, &mut doc, "BI");
        click(&mut s, &mut doc, 10.0, 0.0);
        feed(&mut s, &mut doc, "X");
        feed(&mut s, &mut doc, "1");

        let def = doc.definitions().by_name("窓").expect("あるはず");
        let bindings = &doc.definitions().get(def).expect("引ける").bindings;
        assert_eq!(bindings.len(), 1, "束縛ができる");
        assert_eq!(bindings[0].slot, cad_core::component::Slot::LineBx, "終点X");
    }

    /// **クリック位置に近いつまみが選ばれること。**
    ///
    /// 始点側をクリックすれば始点、終点側なら終点。
    #[test]
    fn the_nearest_handle_is_chosen() {
        let (mut s, mut doc) = setup_two_line_component();
        feed(&mut s, &mut doc, "PA");
        feed(&mut s, &mut doc, "窓");
        feed(&mut s, &mut doc, "幅");
        feed(&mut s, &mut doc, "900");
        feed(&mut s, &mut doc, "BE");
        click(&mut s, &mut doc, 5.0, 0.0);

        // 始点 (0,0) 側をクリックする。
        feed(&mut s, &mut doc, "BI");
        click(&mut s, &mut doc, 0.5, 0.0);
        feed(&mut s, &mut doc, "Y");
        feed(&mut s, &mut doc, "1");

        let def = doc.definitions().by_name("窓").expect("あるはず");
        let bindings = &doc.definitions().get(def).expect("引ける").bindings;
        assert_eq!(
            bindings[0].slot,
            cad_core::component::Slot::LineAy,
            "始点Y が選ばれる"
        );
    }

    /// 式も打てること（番号でなくてもよい）。
    #[test]
    fn bind_by_click_still_accepts_an_expression() {
        let (mut s, mut doc) = setup_two_line_component();
        feed(&mut s, &mut doc, "PA");
        feed(&mut s, &mut doc, "窓");
        feed(&mut s, &mut doc, "幅");
        feed(&mut s, &mut doc, "900");
        feed(&mut s, &mut doc, "BE");
        click(&mut s, &mut doc, 5.0, 0.0);

        feed(&mut s, &mut doc, "BI");
        click(&mut s, &mut doc, 10.0, 0.0);
        feed(&mut s, &mut doc, "X");
        feed(&mut s, &mut doc, "幅 * 2");

        let def = doc.definitions().by_name("窓").expect("あるはず");
        let bindings = &doc.definitions().get(def).expect("引ける").bindings;
        assert_eq!(bindings.len(), 1);
        assert_eq!(
            bindings[0].expr,
            cad_core::expr::parse("幅 * 2").expect("解析")
        );
    }

    /// 番号が範囲外なら断ること。
    #[test]
    fn an_out_of_range_parameter_number_is_reported() {
        let (mut s, mut doc) = setup_two_line_component();
        feed(&mut s, &mut doc, "PA");
        feed(&mut s, &mut doc, "窓");
        feed(&mut s, &mut doc, "幅");
        feed(&mut s, &mut doc, "900");
        feed(&mut s, &mut doc, "BE");
        click(&mut s, &mut doc, 5.0, 0.0);

        feed(&mut s, &mut doc, "BI");
        click(&mut s, &mut doc, 10.0, 0.0);
        feed(&mut s, &mut doc, "X");
        feed(&mut s, &mut doc, "9");
        assert!(s.cmdline.history().any(|l| l.text.contains("番号は 1〜1")));
    }

    /// X / Y 以外を入力したら断ること。
    #[test]
    fn the_axis_must_be_x_or_y() {
        let (mut s, mut doc) = setup_two_line_component();
        feed(&mut s, &mut doc, "PA");
        feed(&mut s, &mut doc, "窓");
        feed(&mut s, &mut doc, "幅");
        feed(&mut s, &mut doc, "900");
        feed(&mut s, &mut doc, "BE");
        click(&mut s, &mut doc, 5.0, 0.0);

        feed(&mut s, &mut doc, "BI");
        click(&mut s, &mut doc, 10.0, 0.0);
        feed(&mut s, &mut doc, "Z");
        assert!(s.cmdline.history().any(|l| l.kind == LineKind::Error));
        assert!(s.has_active_tool(), "断られてもコマンドは続く");
    }

    /// **編集中に描いた図形はまだ束縛できないこと。**
    ///
    /// 定義にはまだ入っていないので、指す添字が決まらない。
    #[test]
    fn a_freshly_drawn_entity_cannot_be_bound_yet() {
        let (mut s, mut doc) = setup_two_line_component();
        feed(&mut s, &mut doc, "PA");
        feed(&mut s, &mut doc, "窓");
        feed(&mut s, &mut doc, "幅");
        feed(&mut s, &mut doc, "900");
        feed(&mut s, &mut doc, "BE");
        click(&mut s, &mut doc, 5.0, 0.0);

        // 編集中に 1 本描く。
        draw_line(&mut s, &mut doc, "0,20", "10,20");

        feed(&mut s, &mut doc, "BI");
        click(&mut s, &mut doc, 5.0, 20.0);
        assert!(s
            .cmdline
            .history()
            .any(|l| l.text.contains("まだ束縛できません")));
    }

    /// 編集していないときは、これまでどおり名前から辿れること。
    #[test]
    fn bind_still_works_from_the_command_line_when_not_editing() {
        let (mut s, mut doc) = setup_two_line_component();
        feed(&mut s, &mut doc, "PA");
        feed(&mut s, &mut doc, "窓");
        feed(&mut s, &mut doc, "幅");
        feed(&mut s, &mut doc, "900");

        feed(&mut s, &mut doc, "BI");
        feed(&mut s, &mut doc, "窓");
        feed(&mut s, &mut doc, "0");
        feed(&mut s, &mut doc, "終点X");
        feed(&mut s, &mut doc, "1"); // 番号でも選べる

        let def = doc.definitions().by_name("窓").expect("あるはず");
        assert_eq!(
            doc.definitions().get(def).expect("引ける").bindings.len(),
            1
        );
    }

    /// 編集中でないのに図形をクリックしたら案内すること。
    #[test]
    fn clicking_outside_an_edit_is_guided() {
        let (mut s, mut doc) = setup_two_line_component();
        feed(&mut s, &mut doc, "BI");
        click(&mut s, &mut doc, 5.0, 0.0);
        assert!(s.cmdline.history().any(|l| l.text.contains("EDITCOMP")));
    }

    // ---- 名前は打ったまま受ける（Issue #105） ----------------------------

    /// 線分 2 本を `name` という名前のコンポーネントにする。
    fn component_named(name: &str) -> (Session, Document) {
        let (mut s, mut doc) = setup_two_lines_selected();
        feed(&mut s, &mut doc, "B");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, name);
        assert_eq!(instance_count(&doc), 1, "前提: 「{name}」ができる");
        (s, doc)
    }

    fn definition_names(doc: &Document) -> Vec<String> {
        doc.definitions()
            .iter()
            .map(|(_, d)| d.name.clone())
            .collect()
    }

    /// `INSERT` で `typed` を打つと定義が決まり、位置の指定へ進むこと。
    fn assert_insert_finds(s: &mut Session, doc: &mut Document, typed: &str) {
        let before = instance_count(doc);
        feed(s, doc, "I");
        feed(s, doc, typed);
        assert_eq!(s.prompt(), "挿入位置を指定:", "「{typed}」が引ける");
        feed(s, doc, "100,0");
        enter(s, doc);
        enter(s, doc);
        assert_eq!(instance_count(doc), before + 1);
    }

    #[test]
    fn insert_finds_a_name_with_a_long_vowel_mark() {
        let (mut s, mut doc) = setup_two_lines_selected();
        feed(&mut s, &mut doc, "B");
        feed(&mut s, &mut doc, "0,0");
        enter(&mut s, &mut doc); // 既定名
        assert_insert_finds(&mut s, &mut doc, "コンポーネント1");
    }

    #[test]
    fn bind_finds_a_name_with_a_long_vowel_mark() {
        let (mut s, mut doc) = setup_two_lines_selected();
        feed(&mut s, &mut doc, "B");
        feed(&mut s, &mut doc, "0,0");
        enter(&mut s, &mut doc); // 既定名
        feed(&mut s, &mut doc, "BI");
        feed(&mut s, &mut doc, "コンポーネント1");
        assert!(
            s.prompt().starts_with("束縛する要素の番号を入力"),
            "{}",
            s.prompt()
        );
    }

    #[test]
    fn component_keeps_the_typed_name() {
        for name in ["コンポーネント2", "door", "ｄｏｏｒ", "1.50"] {
            let (_, doc) = component_named(name);
            assert_eq!(definition_names(&doc), vec![name.to_owned()]);
        }
        let (_, doc) = component_named("  扉ー\u{3000}");
        assert_eq!(definition_names(&doc), vec!["扉ー".to_owned()]);
    }

    #[test]
    fn redefine_finds_a_name_with_a_long_vowel_mark() {
        let (mut s, mut doc) = component_named("データー");
        draw_line(&mut s, &mut doc, "0,9", "10,9");
        let added = doc.entities().ids().last().expect("いま描いた線分");
        s.selection.clear();
        s.selection.insert(added);
        feed(&mut s, &mut doc, "RD");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "データー");
        let def = doc.definitions().by_name("データー").expect("あるはず");
        assert_eq!(
            doc.definitions().get(def).expect("引ける").entities.len(),
            1,
            "中身が差し替わる"
        );
    }

    #[test]
    fn group_keeps_the_typed_name() {
        for name in ["データー", "wall"] {
            let (mut s, mut doc) = setup_two_lines_selected();
            feed(&mut s, &mut doc, "G");
            feed(&mut s, &mut doc, name);
            assert!(doc.groups().by_name(name).is_some(), "「{name}」のまま");
        }
    }

    /// 打ったままで見つからなければ、表記の違いだけの名前（1 つに決まるとき）でも引く。
    #[test]
    fn a_definition_is_also_found_by_the_former_reading() {
        for (name, typed) in [
            ("BOX", "box"),
            ("BOX", "ＢＯＸ"),
            ("1", "1"),
            ("1", "１"),
            ("1.5", "1.50"),
            // 直す前の版で長音が `-` になって作られた定義。
            ("コンポ-ネント2", "コンポーネント2"),
            ("コンポ-ネント2", "コンポ-ネント2"),
        ] {
            let (mut s, mut doc) = component_named(name);
            assert_insert_finds(&mut s, &mut doc, typed);
        }
    }

    /// 両方あるときは、打ったとおりの方を引く。どちらとも違えば、選ばずに聞く。
    #[test]
    fn an_exact_definition_name_wins_over_the_former_reading() {
        let (mut s, mut doc) = component_named("DOOR");
        draw_line(&mut s, &mut doc, "0,9", "10,9");
        let added = doc.entities().ids().last().expect("いま描いた線分");
        s.selection.clear();
        s.selection.insert(added);
        feed(&mut s, &mut doc, "B");
        feed(&mut s, &mut doc, "0,0");
        // 大文字小文字だけ違う名前は別の定義になる（同名の判定は完全一致）。
        feed(&mut s, &mut doc, "door");
        assert_eq!(definition_names(&doc), vec!["DOOR", "door"]);

        for (typed, expected) in [("door", "door"), ("DOOR", "DOOR")] {
            let before = instance_count(&doc);
            feed(&mut s, &mut doc, "I");
            feed(&mut s, &mut doc, typed);
            feed(&mut s, &mut doc, "100,0");
            enter(&mut s, &mut doc);
            enter(&mut s, &mut doc);
            let placed = doc
                .entities()
                .iter()
                .filter_map(|(_, e)| match &e.geom {
                    cad_core::Geometry::Instance(i) => Some(i.definition),
                    _ => None,
                })
                .last()
                .expect("あるはず");
            assert_eq!(instance_count(&doc), before + 1, "{typed}");
            assert_eq!(doc.definitions().by_name(expected), Some(placed), "{typed}");
        }

        // どちらの綴りでもなければ選ばずに聞く。
        let before = instance_count(&doc);
        feed(&mut s, &mut doc, "I");
        feed(&mut s, &mut doc, "Door");
        assert_eq!(s.prompt(), "コンポーネント名を入力:");
        let last = s.cmdline.history().last().expect("案内");
        assert!(last.text.contains("DOOR、door"), "{}", last.text);
        assert_eq!(instance_count(&doc), before);
    }

    /// 大文字小文字・全角半角だけの違いは、当たるのが 1 つなら引ける。
    /// 2 つ以上なら選ばず、INSERT / BIND / PARAM / REDEFINE が同じ文で断る。
    #[test]
    fn near_names_are_found_only_when_unique() {
        for typed in ["DOOR", "Door", "ｄｏｏｒ"] {
            let (mut s, mut doc) = component_named("door");
            assert_insert_finds(&mut s, &mut doc, typed);
        }

        for command in ["I", "BI", "PA", "RD"] {
            let (mut s, mut doc) = component_named("Door");
            draw_line(&mut s, &mut doc, "0,9", "10,9");
            let added = doc.entities().ids().last().expect("いま描いた線分");
            s.selection.clear();
            s.selection.insert(added);
            feed(&mut s, &mut doc, "B");
            feed(&mut s, &mut doc, "0,0");
            feed(&mut s, &mut doc, "door");

            let placed = doc.entities().ids().last().expect("インスタンス");
            s.selection.insert(placed);
            feed(&mut s, &mut doc, command);
            if command == "RD" {
                feed(&mut s, &mut doc, "0,0");
            }
            feed(&mut s, &mut doc, "DOOR");
            let last = s.cmdline.history().last().expect("案内");
            assert_eq!(
                last.text,
                "「DOOR」に近い名前が複数あります: Door、door。一覧の綴りのとおりに打ってください",
                "{command}"
            );
            assert!(s.has_active_tool(), "{command}");
        }
    }

    #[test]
    fn redefine_reports_the_available_component_names() {
        let (mut s, mut doc) = component_named("枠");
        draw_line(&mut s, &mut doc, "0,9", "10,9");
        let added = doc.entities().ids().last().expect("いま描いた線分");
        s.selection.clear();
        s.selection.insert(added);
        feed(&mut s, &mut doc, "RD");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "ない名前");
        let last = s.cmdline.history().last().expect("案内");
        assert_eq!(last.text, "「ない名前」がありません。あるのは: 枠");
        assert!(s.has_active_tool());
    }

    /// `コンポ-ネント2`（線分 2 本）と `コンポーネント2`（線分 1 本）がある図面。
    fn two_definitions_differing_in_the_long_vowel_mark() -> (Session, Document) {
        let (mut s, mut doc) = component_named("コンポ-ネント2");
        draw_line(&mut s, &mut doc, "0,9", "10,9");
        let added = doc.entities().ids().last().expect("いま描いた線分");
        s.selection.clear();
        s.selection.insert(added);
        feed(&mut s, &mut doc, "B");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "コンポーネント2");
        assert_eq!(doc.definitions().len(), 2, "前提");
        s.selection.clear();
        (s, doc)
    }

    fn definition<'a>(doc: &'a Document, name: &str) -> &'a cad_core::component::Definition {
        let id = doc.definitions().by_name(name).expect("あるはず");
        doc.definitions().get(id).expect("引ける")
    }

    /// INSERT / BIND / PARAM / REDEFINE のどれも、打ったとおりの定義に当たること。
    #[test]
    fn every_name_step_takes_the_typed_spelling() {
        let (typed, other) = ("コンポーネント2", "コンポ-ネント2");

        let (mut s, mut doc) = two_definitions_differing_in_the_long_vowel_mark();
        let before = instance_count(&doc);
        assert_insert_finds(&mut s, &mut doc, typed);
        assert_eq!(instance_count(&doc), before + 1);
        let placed = doc.entities().iter().filter_map(|(_, e)| match &e.geom {
            cad_core::Geometry::Instance(i) => Some(i.definition),
            _ => None,
        });
        assert_eq!(placed.last(), doc.definitions().by_name(typed), "I");

        let (mut s, mut doc) = two_definitions_differing_in_the_long_vowel_mark();
        for text in ["PA", typed, "幅", "30", "BI", typed, "0", "終点X", "1"] {
            feed(&mut s, &mut doc, text);
        }
        assert_eq!(definition(&doc, typed).params.len(), 1, "PA");
        assert_eq!(definition(&doc, typed).bindings.len(), 1, "BI");
        assert!(definition(&doc, other).params.is_empty(), "PA");
        assert!(definition(&doc, other).bindings.is_empty(), "BI");

        // BIND だけでも確かめる（上は PARAM が先に失敗すると BIND を見られない）。
        let (mut s, mut doc) = two_definitions_differing_in_the_long_vowel_mark();
        feed(&mut s, &mut doc, "BI");
        feed(&mut s, &mut doc, typed);
        assert!(s.prompt().contains("0: "), "{}", s.prompt());
        assert!(!s.prompt().contains("1: "), "BI: 線分 1 本の方");

        let (mut s, mut doc) = two_definitions_differing_in_the_long_vowel_mark();
        for y in ["20", "21", "22"] {
            draw_line(&mut s, &mut doc, &format!("0,{y}"), &format!("10,{y}"));
        }
        let added: Vec<_> = doc.entities().ids().collect();
        s.selection.clear();
        for id in added.iter().rev().take(3) {
            s.selection.insert(*id);
        }
        for text in ["RD", "0,0", typed] {
            feed(&mut s, &mut doc, text);
        }
        assert_eq!(definition(&doc, typed).entities.len(), 3, "RD");
        assert_eq!(definition(&doc, other).entities.len(), 2, "RD");
    }

    /// 名前の段階でのクリックと座標は、理由を出して断る。
    #[test]
    fn name_steps_explain_why_they_refuse() {
        for (command, noun) in [("B", "コンポーネント名"), ("G", "グループ名")] {
            let (mut s, mut doc) = setup_two_lines_selected();
            feed(&mut s, &mut doc, command);
            if command == "B" {
                feed(&mut s, &mut doc, "0,0");
            }
            let at = Point2::new(5.0, 5.0);
            s.handle_click(at, false, 1.0, &mut doc, &mut selection::ScanAll);
            let last = s.cmdline.history().last().expect("案内");
            assert_eq!(last.text, format!("{noun}を入力してください"), "{command}");
            feed(&mut s, &mut doc, "8,20");
            let last = s.cmdline.history().last().expect("案内");
            assert_eq!(
                last.text, "「8,20」は座標の書式なので名前にできません。別の名前を入力してください",
                "{command}"
            );
        }
    }

    /// BIND の最初の段階に座標を打つと、編集中はクリックを、編集していなければ名前を促す。
    #[test]
    fn bind_asks_for_a_click_or_a_name_when_a_coordinate_is_typed() {
        let last = |s: &Session| s.cmdline.history().last().expect("案内").text.clone();

        let (mut s, mut doc) = setup_two_line_component();
        feed(&mut s, &mut doc, "BE");
        click(&mut s, &mut doc, 5.0, 0.0);
        assert!(s.editing().is_some(), "前提: 編集中");
        feed(&mut s, &mut doc, "BI");
        feed(&mut s, &mut doc, "100,0");
        assert_eq!(last(&s), "図形の上をクリックしてください");

        let (mut s, mut doc) = component_named("枠");
        feed(&mut s, &mut doc, "BI");
        feed(&mut s, &mut doc, "100,0");
        assert_eq!(last(&s), "「100,0」がありません。あるのは: 枠");
    }

    /// 名前を打つ段階で座標を打っても、その座標が名前にはならないこと。
    #[test]
    fn coordinates_do_not_become_names() {
        for command in ["B", "G"] {
            for typed in ["100,50", "@10,0", "１００、５０"] {
                let (mut s, mut doc) = setup_two_lines_selected();
                feed(&mut s, &mut doc, command);
                if command == "B" {
                    feed(&mut s, &mut doc, "0,0");
                }
                feed(&mut s, &mut doc, typed);
                assert!(doc.definitions().is_empty(), "{command} {typed}");
                assert!(doc.groups().by_name(typed).is_none(), "{command} {typed}");
                assert!(s.has_active_tool(), "断られてもコマンドは続く");
            }
        }
    }

    /// 名前の段階を生で受けても、回転角・倍率は全角でも数値、`X` / `Y` は小文字でも効く。
    #[test]
    fn options_after_the_name_are_still_interpreted() {
        let (mut s, mut doc) = component_named("BOX");
        feed(&mut s, &mut doc, "I");
        feed(&mut s, &mut doc, "box");
        feed(&mut s, &mut doc, "100,0");
        feed(&mut s, &mut doc, "９０");
        feed(&mut s, &mut doc, "２");
        assert_eq!(instance_count(&doc), 2);

        feed(&mut s, &mut doc, "PA");
        feed(&mut s, &mut doc, "box");
        feed(&mut s, &mut doc, "幅");
        feed(&mut s, &mut doc, "30");
        feed(&mut s, &mut doc, "BI");
        feed(&mut s, &mut doc, "box");
        feed(&mut s, &mut doc, "0");
        feed(&mut s, &mut doc, "終点X");
        feed(&mut s, &mut doc, "1");
        let def = doc.definitions().by_name("BOX").expect("あるはず");
        assert_eq!(
            doc.definitions().get(def).expect("引ける").bindings.len(),
            1
        );
    }
}

#[cfg(test)]
mod dimension_tests {
    //! 寸法入力への参加と直接距離入力（Issue #20 段階 B、ADR-0036）。
    //!
    //! 参加しているツール（LINE / PLINE の 2 点目以降、MOVE / COPY / STRETCH の目的点）
    //! でだけ数値 1 つが「カーソル方向の長さ」になり、それ以外では数値の意味が変わらないこと。

    use super::*;
    use cad_core::geom::tolerance::eq_len;

    fn feed(s: &mut Session, doc: &mut Document, text: &str) {
        s.handle_submission(Submission::Text(text.to_owned()), doc);
    }

    fn p(x: f64, y: f64) -> Point2 {
        Point2::new(x, y)
    }

    fn assert_point(actual: Point2, expected: Point2) {
        assert!(
            eq_len(actual.x, expected.x) && eq_len(actual.y, expected.y),
            "{actual:?} != {expected:?}"
        );
    }

    fn lines(doc: &Document) -> Vec<cad_core::geom::Line> {
        doc.entities()
            .iter()
            .filter_map(|(_, e)| match &e.geom {
                Geometry::Line(l) => Some(*l),
                _ => None,
            })
            .collect()
    }

    fn last_error(s: &Session) -> Option<String> {
        s.cmdline
            .history()
            .filter(|l| l.kind == LineKind::Error)
            .last()
            .map(|l| l.text.clone())
    }

    /// LINE を始めて 1 点目を (0,0) に置いた状態。
    fn line_from_origin() -> (Session, Document) {
        let mut s = Session::new();
        let mut doc = Document::new();
        feed(&mut s, &mut doc, "L");
        feed(&mut s, &mut doc, "0,0");
        (s, doc)
    }

    #[test]
    fn only_the_declared_tools_participate() {
        let mut s = Session::new();
        let mut doc = Document::new();
        feed(&mut s, &mut doc, "L");
        assert_eq!(s.dimension_base(), None, "LINE の 1 点目は基点が無い");
        feed(&mut s, &mut doc, "3,4");
        assert_eq!(s.dimension_base(), Some(p(3.0, 4.0)));

        for (cmd, first) in [("PL", "1,1"), ("C", "1,1"), ("A", "1,1"), ("REC", "1,1")] {
            s.cancel();
            feed(&mut s, &mut doc, cmd);
            feed(&mut s, &mut doc, first);
            let expected = matches!(cmd, "PL" | "REC").then(|| p(1.0, 1.0));
            assert_eq!(s.dimension_base(), expected, "{cmd}");
        }
    }

    #[test]
    fn a_number_in_line_is_a_length_toward_the_cursor() {
        let (mut s, mut doc) = line_from_origin();
        s.set_cursor(Some(p(0.0, 30.0)));
        feed(&mut s, &mut doc, "100");
        let l = lines(&doc);
        assert_eq!(l.len(), 1, "線分ができる: {:?}", last_error(&s));
        assert_point(l[0].a, p(0.0, 0.0));
        assert_point(l[0].b, p(0.0, 100.0));

        // 次の点は新しい基点から。カーソルの距離は関係なく向きだけを使う。
        s.set_cursor(Some(p(-3.0, 104.0)));
        feed(&mut s, &mut doc, "１０"); // 全角
        let l = lines(&doc);
        assert_eq!(l.len(), 2);
        assert_point(l[1].a, p(0.0, 100.0));
        assert_point(l[1].b, p(-6.0, 108.0));
    }

    #[test]
    fn direct_distance_without_a_direction_is_an_error() {
        for cursor in [None, Some(p(0.0, 0.0))] {
            let (mut s, mut doc) = line_from_origin();
            s.set_cursor(cursor);
            feed(&mut s, &mut doc, "100");
            assert!(lines(&doc).is_empty(), "カーソル {cursor:?}");
            assert!(s.has_active_tool(), "コマンドは続く");
            assert!(
                last_error(&s).is_some_and(|e| e.contains("向きが決まりません")),
                "{:?}",
                last_error(&s)
            );
        }
    }

    #[test]
    fn zero_and_negative_lengths_are_rejected() {
        for text in ["0", "-5", "0.0"] {
            let (mut s, mut doc) = line_from_origin();
            s.set_cursor(Some(p(10.0, 0.0)));
            feed(&mut s, &mut doc, text);
            assert!(lines(&doc).is_empty(), "{text}");
            assert!(
                last_error(&s).is_some_and(|e| e.contains("長さ")),
                "{text}: {:?}",
                last_error(&s)
            );
        }
    }

    /// 指数表記（`1e3`）は直接距離入力にしない。欄の表示（数値以外として通常の入力欄に
    /// 戻る）と同じ分類を使い、以前どおり「座標を指定してください」で止める。
    /// `parse_number` は 1000 と読めるので、それを使うと表示と結果が食い違う。
    #[test]
    fn exponent_notation_is_not_a_direct_distance() {
        for text in ["1e3", "1E3", "１ｅ３"] {
            let (mut s, mut doc) = line_from_origin();
            s.set_cursor(Some(p(0.0, 30.0)));
            feed(&mut s, &mut doc, text);
            assert!(lines(&doc).is_empty(), "{text}: 線は引かれない");
            assert!(
                last_error(&s).is_some_and(|e| e.contains("座標を指定")),
                "{text}: {:?}",
                last_error(&s)
            );
        }
    }

    /// 参加しないツールの数値の読み方は変えない（CIRCLE の半径は指数表記も読める）。
    #[test]
    fn non_participating_tools_still_read_exponents() {
        let mut s = Session::new();
        let mut doc = Document::new();
        feed(&mut s, &mut doc, "C");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "1e1");
        let radius = doc
            .entities()
            .iter()
            .find_map(|(_, e)| match &e.geom {
                Geometry::Circle(c) => Some(c.radius),
                _ => None,
            })
            .expect("円ができる");
        assert!(eq_len(radius, 10.0), "半径 {radius}");
    }

    /// 座標の書式とオプションは従来どおり。何も付けなければ絶対座標。
    #[test]
    fn coordinates_and_options_keep_their_meaning() {
        let (mut s, mut doc) = line_from_origin();
        s.set_cursor(Some(p(0.0, 30.0)));
        feed(&mut s, &mut doc, "100,50");
        feed(&mut s, &mut doc, "@10,0");
        feed(&mut s, &mut doc, "@10<90");
        feed(&mut s, &mut doc, "C");
        let l = lines(&doc);
        assert_eq!(l.len(), 4, "{:?}", last_error(&s));
        assert_point(l[0].b, p(100.0, 50.0));
        assert_point(l[1].b, p(110.0, 50.0));
        assert_point(l[2].b, p(110.0, 60.0));
        assert_point(l[3].b, p(0.0, 0.0));
        assert!(!s.has_active_tool(), "C で閉じて終わる");
    }

    #[test]
    fn polyline_takes_a_length_after_the_first_point() {
        let mut s = Session::new();
        let mut doc = Document::new();
        feed(&mut s, &mut doc, "PL");
        feed(&mut s, &mut doc, "0,0");
        s.set_cursor(Some(p(5.0, 0.0)));
        feed(&mut s, &mut doc, "20");
        assert_eq!(s.last_point(), Some(p(20.0, 0.0)));
    }

    /// 図形を 1 つ作って選択した状態。
    fn selected_line() -> (Session, Document, cad_core::EntityId) {
        let mut s = Session::new();
        let mut doc = Document::new();
        feed(&mut s, &mut doc, "L");
        feed(&mut s, &mut doc, "10,0");
        feed(&mut s, &mut doc, "20,0");
        s.handle_submission(Submission::Empty, &mut doc);
        let id = doc.entities().ids().next().expect("あるはず");
        s.selection.insert(id);
        (s, doc, id)
    }

    fn line_of(doc: &Document, id: cad_core::EntityId) -> cad_core::geom::Line {
        match &doc.entities().get(id).expect("あるはず").geom {
            Geometry::Line(l) => *l,
            other => panic!("線分のはず: {other:?}"),
        }
    }

    #[test]
    fn move_copy_and_stretch_take_a_length_for_the_second_point() {
        for cmd in ["M", "CO", "S"] {
            let (mut s, mut doc, id) = selected_line();
            feed(&mut s, &mut doc, cmd);
            assert_eq!(s.dimension_base(), None, "{cmd}: 基点の前は参加しない");
            feed(&mut s, &mut doc, "0,0");
            assert_eq!(s.dimension_base(), Some(p(0.0, 0.0)), "{cmd}");
            s.set_cursor(Some(p(0.0, 3.0)));
            feed(&mut s, &mut doc, "5");
            let moved = doc
                .entities()
                .iter()
                .filter_map(|(_, e)| match &e.geom {
                    Geometry::Line(l) => Some(*l),
                    _ => None,
                })
                .any(|l| eq_len(l.a.y, 5.0) && eq_len(l.b.y, 5.0));
            assert!(moved, "{cmd}: 真上に 5 ずれた線がある {:?}", last_error(&s));
            if cmd == "CO" {
                assert_point(line_of(&doc, id).a, p(10.0, 0.0));
            }
        }
    }

    /// ROTATE の数値は角度のまま（カーソル方向の長さにならない）。
    #[test]
    fn rotate_keeps_numbers_as_angles() {
        let (mut s, mut doc, id) = selected_line();
        feed(&mut s, &mut doc, "RO");
        feed(&mut s, &mut doc, "0,0");
        assert_eq!(s.dimension_base(), None, "ROTATE は参加しない");
        s.set_cursor(Some(p(100.0, 0.0)));
        feed(&mut s, &mut doc, "90");
        let l = line_of(&doc, id);
        assert_point(l.a, p(0.0, 10.0));
        assert_point(l.b, p(0.0, 20.0));
    }

    /// SCALE の数値は倍率のまま。
    #[test]
    fn scale_keeps_numbers_as_factors() {
        let (mut s, mut doc, id) = selected_line();
        feed(&mut s, &mut doc, "SC");
        feed(&mut s, &mut doc, "0,0");
        assert_eq!(s.dimension_base(), None, "SCALE は参加しない");
        s.set_cursor(Some(p(0.0, 100.0)));
        feed(&mut s, &mut doc, "2");
        let l = line_of(&doc, id);
        assert_point(l.a, p(20.0, 0.0));
        assert_point(l.b, p(40.0, 0.0));
    }

    /// CIRCLE の数値は半径のまま。
    #[test]
    fn circle_keeps_numbers_as_radii() {
        let mut s = Session::new();
        let mut doc = Document::new();
        feed(&mut s, &mut doc, "C");
        feed(&mut s, &mut doc, "5,5");
        s.set_cursor(Some(p(100.0, 5.0)));
        feed(&mut s, &mut doc, "3");
        let circle = doc
            .entities()
            .iter()
            .find_map(|(_, e)| match &e.geom {
                Geometry::Circle(c) => Some(*c),
                _ => None,
            })
            .expect("円ができる");
        assert!(eq_len(circle.radius, 3.0), "半径 {}", circle.radius);
        assert_point(circle.center, p(5.0, 5.0));
    }

    /// 参加していないツールでは数値は従来どおり Number として届く
    /// （LINE の 1 点目は従来どおり「座標を指定してください」）。
    #[test]
    fn non_participating_steps_see_numbers_as_before() {
        let mut s = Session::new();
        let mut doc = Document::new();
        feed(&mut s, &mut doc, "L");
        s.set_cursor(Some(p(10.0, 10.0)));
        feed(&mut s, &mut doc, "100");
        assert_eq!(s.last_point(), None, "点は入らない");
        assert!(
            last_error(&s).is_some_and(|e| e.contains("座標を指定")),
            "{:?}",
            last_error(&s)
        );

        s.cancel();
        feed(&mut s, &mut doc, "A");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "100");
        assert!(doc.entities().is_empty(), "ARC の通過点は数値で決まらない");
        assert!(last_error(&s).is_some_and(|e| e.contains("点を指定")));
    }
}

#[cfg(test)]
mod ui_start_tests {
    //! リボンなど UI のボタンからコマンドを始める入口（`start_command_from_ui`）。
    //! 「コマンド名を打つのと同じ扱い」になっていることを固定する（ADR-0037）。

    use super::*;

    fn feed(s: &mut Session, doc: &mut Document, text: &str) {
        s.handle_submission(Submission::Text(text.to_owned()), doc);
    }

    fn inputs(s: &Session) -> Vec<String> {
        s.cmdline
            .history()
            .filter(|l| l.kind == LineKind::Input)
            .map(|l| l.text.clone())
            .collect()
    }

    /// 押すと履歴に `> LINE` が残り、ツールが始まり、続けて打った座標が始点に入る。
    #[test]
    fn starts_the_tool_and_records_the_name() {
        let mut s = Session::new();
        let mut doc = Document::new();
        s.start_command_from_ui("LINE", &mut doc);
        assert_eq!(inputs(&s), vec!["> LINE"]);
        assert_eq!(s.active_command(), Some("LINE"));

        feed(&mut s, &mut doc, "10,10");
        assert_eq!(s.last_point(), Some(Point2::new(10.0, 10.0)));
    }

    /// 実行中に別のコマンドを押すと、実行中のものを中断してから始める。
    /// 名前を文字列としてツールへ流していないこと（流すと CIRCLE が LINE のオプション扱いになる）。
    #[test]
    fn interrupts_the_running_command() {
        let mut s = Session::new();
        let mut doc = Document::new();
        s.start_command_from_ui("LINE", &mut doc);
        feed(&mut s, &mut doc, "0,0");
        s.start_command_from_ui("CIRCLE", &mut doc);

        assert_eq!(s.active_command(), Some("CIRCLE"));
        assert_eq!(s.last_point(), None, "LINE の始点は捨てられている");
        assert!(
            s.cmdline.history().any(|l| l.text == "*取り消し*"),
            "中断したことが履歴に残る"
        );
        assert!(
            !s.cmdline.history().any(|l| l.kind == LineKind::Error),
            "オプションとして解釈されたエラーが無い"
        );
        assert_eq!(inputs(&s), vec!["> LINE", "> 0,0", "> CIRCLE"]);
    }

    /// 何も実行していなければ選択は残る（選んでから MOVE を押す使い方）。
    #[test]
    fn keeps_the_selection_when_idle() {
        let mut s = Session::new();
        let mut doc = Document::new();
        feed(&mut s, &mut doc, "L");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "10,0");
        s.handle_submission(Submission::Empty, &mut doc);
        let id = doc.entities().ids().next().expect("線分がある");
        s.selection.insert(id);

        s.start_command_from_ui("MOVE", &mut doc);
        assert_eq!(s.active_command(), Some("MOVE"));
        assert!(s.wants_point(), "選択済みなので基点の入力へ進んでいる");
        assert_eq!(s.selection.len(), 1);
    }

    /// 押した後の空 Enter で同じコマンドが再実行される。
    #[test]
    fn empty_enter_repeats_the_pressed_command() {
        let mut s = Session::new();
        let mut doc = Document::new();
        s.start_command_from_ui("CIRCLE", &mut doc);
        s.cancel();
        s.handle_submission(Submission::Empty, &mut doc);
        assert_eq!(s.active_command(), Some("CIRCLE"));
    }

    /// 即時実行のコマンドも同じ入口で動き、再実行の対象になる。
    #[test]
    fn immediate_commands_run_and_are_remembered() {
        let mut s = Session::new();
        let mut doc = Document::new();
        feed(&mut s, &mut doc, "L");
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "10,0");
        s.handle_submission(Submission::Empty, &mut doc);
        assert_eq!(doc.entities().len(), 1);

        s.start_command_from_ui("UNDO", &mut doc);
        assert_eq!(doc.entities().len(), 0);
        assert_eq!(s.cmdline.last_command(), Some("UNDO"));

        s.start_command_from_ui("LAYER", &mut doc);
        assert_eq!(s.take_ui_actions(), vec![UiAction::ToggleLayerPanel]);
    }

    /// パネルを開閉するだけのコマンド（LAYER / COMPONENTS / PROPERTIES）は、実行中のコマンドを中断しない。
    /// 確定前の POLYLINE の点・打ちかけの文字・再実行の対象がそのまま残る。
    #[test]
    fn panel_commands_keep_the_running_command() {
        let mut s = Session::new();
        let mut doc = Document::new();
        s.start_command_from_ui("POLYLINE", &mut doc);
        feed(&mut s, &mut doc, "0,0");
        feed(&mut s, &mut doc, "10,0");
        s.cmdline.set_input_for_test("20,");

        for (name, action) in [
            ("LAYER", UiAction::ToggleLayerPanel),
            ("COMPONENTS", UiAction::ToggleComponentPanel),
            ("PROPERTIES", UiAction::TogglePropertiesPanel),
        ] {
            s.start_command_from_ui(name, &mut doc);
            assert_eq!(s.take_ui_actions(), vec![action], "{name}");
            assert_eq!(s.active_command(), Some("POLYLINE"), "{name} で中断しない");
            assert_eq!(s.last_point(), Some(Point2::new(10.0, 0.0)));
            assert_eq!(s.cmdline.input(), "20,", "打ちかけも残る");
        }
        assert_eq!(
            s.cmdline.last_command(),
            Some("POLYLINE"),
            "再実行の対象は変えない"
        );
        assert!(!s.cmdline.history().any(|l| l.text == "*取り消し*"));

        s.cmdline.set_input_for_test("");
        feed(&mut s, &mut doc, "10,10");
        s.handle_submission(Submission::Empty, &mut doc);
        assert_eq!(doc.entities().len(), 1, "ポリラインは最後まで描ける");
    }

    /// ツールとして動くもの（ZOOM）や図面を入れ替える即時コマンド（NEW）は中断する。
    #[test]
    fn other_commands_still_interrupt() {
        for name in ["ZOOM", "NEW"] {
            let mut s = Session::new();
            let mut doc = Document::new();
            s.start_command_from_ui("LINE", &mut doc);
            feed(&mut s, &mut doc, "0,0");
            s.start_command_from_ui(name, &mut doc);
            assert_ne!(s.active_command(), Some("LINE"), "{name} は中断する");
            assert!(
                s.cmdline.history().any(|l| l.text == "*取り消し*"),
                "{name}"
            );
        }
    }

    /// 中断しないものは「パネルを開閉するだけ」の 3 つと、レイヤの全表示と、コピーと、保存の 2 つと、印刷と書き出しと、一覧の窓と、
    /// 実行中のコマンドの手を相手にする UNDO / REDO（ADR-0052）だけ。
    #[test]
    fn only_panel_toggles_saves_and_undo_keep_the_running_command() {
        let keeping: Vec<_> = tools::COMMANDS
            .iter()
            .filter(|c| tools::immediate(c.name).is_some_and(Immediate::keeps_running_command))
            .map(|c| c.name)
            .collect();
        assert_eq!(
            keeping,
            vec![
                "COMPONENTS",
                "UNDO",
                "REDO",
                "LAYER",
                "LAYON",
                "PROPERTIES",
                "COPYCLIP",
                "SAVE",
                "SAVEAS",
                "PRINT",
                "EXPORT",
                "HELP"
            ]
        );
    }

    /// 何も実行していないときに打ちかけの文字があれば捨てる。
    #[test]
    fn discards_half_typed_input() {
        let mut s = Session::new();
        let mut doc = Document::new();
        s.cmdline.set_input_for_test("LI");
        s.start_command_from_ui("CIRCLE", &mut doc);
        assert_eq!(s.cmdline.input(), "");
        assert_eq!(s.active_command(), Some("CIRCLE"));
    }
}
