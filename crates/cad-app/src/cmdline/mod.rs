//! 常設のコマンドライン。
//!
//! AutoCAD のコマンドウィンドウ相当。**キー入力は常にここへ流れる**ので、
//! ユーザーが明示的に入力欄をクリックする必要はない。
//!
//! # IME への配慮（ADR-0002）
//!
//! egui の `TextEdit` は **未確定文字列をアプリのバッファへ直接書き込む**。
//! そのため変換中にバッファを解釈すると、確定前の「にほんご」のような文字列を
//! コマンドとして扱ってしまう。
//!
//! ここでは [`egui::ImeEvent`] を監視して変換中かどうかを追跡し、
//! **変換中は一切確定処理を行わない**。
//! また変換を確定する `Enter` と、コマンドを確定する `Enter` は別の打鍵になる
//! （変換中は winit がキー入力イベントを送らないため、自然にそうなる）。

pub mod actions;
pub mod calc;
pub mod command_help;
pub mod coord;
mod copy_number;
pub mod dimension;
pub mod dynamic;
pub mod hint;
pub mod history;
pub mod history_all;
pub mod keys;
pub mod options;
pub mod prompt;

use std::collections::VecDeque;
use std::time::Duration;

use cad_core::geom::Point2;

use self::dimension::{DimKind, DimState, DimValues, TabOutcome};
use self::dynamic::{Activity, Bounds, Point, Size};
use self::hint::Hint;
use self::history::HistoryView;
use self::history_all::FullHistory;
use self::keys::{DrawingKey, DrawingKeys};

use crate::session::AimChoice;
use crate::text_editor::Ime;
use crate::tools::{self, CommandKind, CommandSpec};

/// 履歴に残す行数。
const HISTORY_LIMIT: usize = 200;
/// 入力欄の `TextEdit` の ID。
const INPUT_ID: &str = "ymcad_cmdline_input";
/// 入力欄の余白 [px]。
const INPUT_MARGIN: egui::Margin = egui::Margin::symmetric(4, 2);
/// 変換中の目印。
const COMPOSING_BADGE: &str = "[変換中]";
/// `[変換中]` の色。
const COMPOSING_COLOR: egui::Color32 = egui::Color32::from_rgb(0xff, 0xc1, 0x07);
/// エラーの色。
const ERROR_COLOR: egui::Color32 = egui::Color32::from_rgb(0xff, 0x70, 0x43);
/// 入力欄のそばに出し続ける知らせの色。スナップの印と同じ。
const NOTE_COLOR: egui::Color32 = crate::render::ON_COLOR;
/// カーソル横の `Area` の ID。
const DYN_AREA_ID: &str = "ymcad_dyn_input";
/// カーソル横の入力欄の幅 [px]。
const DYN_INPUT_WIDTH: f32 = 240.0;
/// カーソル横の表示の最大幅 [px]。長いエラーやプロンプトはここで折り返す。
const DYN_MAX_WIDTH: f32 = 480.0;
/// カーソル横の大きさの見積もり [px]。前フレームの実寸がまだ無いときだけ使う。
const DYN_SIZE_ESTIMATE: Size = Size { w: 260.0, h: 40.0 };
/// カーソル横の背景の不透明度。下の図形が透けて見える程度にする。
const DYN_BACKGROUND_OPACITY: f32 = 0.8;
/// 寸法入力の欄 1 つの幅 [px]。
const DIM_FIELD_WIDTH: f32 = 110.0;
/// 固定した欄の目印（錠前）と枠の色。
const LOCK_COLOR: egui::Color32 = egui::Color32::from_rgb(0xff, 0xc1, 0x07);
/// 錠前を描く正方形の一辺 [px]。形は 16 単位の格子で定義し、この大きさへ拡大縮小する。
const LOCK_SIZE: f32 = 16.0;
/// コマンド候補とエラーの行（入力欄の枠に付属する表示）の `Area`。入力欄の `Area` とは別にする
/// （ADR-0053）。
///
/// 入力欄の枠より後ろに描く。ふだんは重ならないが、作図領域がとても狭くて重なるときに、
/// 打っている文字を隠さないため。
const ATTACHED_AREA: SideArea = SideArea {
    id: "ymcad_dyn_attached",
    measure_id: "ymcad_dyn_attached_measure",
    order: egui::Order::Middle,
    max_width: DYN_MAX_WIDTH,
};
/// ヒント（Issue #27）の `Area`。入力欄の `Area` とは別にする（ADR-0048）。
const HINT_AREA: SideArea = SideArea {
    id: "ymcad_dyn_hint",
    measure_id: "ymcad_dyn_hint_measure",
    order: egui::Order::Foreground,
    max_width: 380.0,
};
/// ヒントの背景の不透明度。入力欄の枠（[`DYN_BACKGROUND_OPACITY`]）より薄くして、主従を分ける。
const HINT_BACKGROUND_OPACITY: f32 = 0.6;
/// ヒントの文字の大きさ [pt]。入力欄の文字より一回り小さくする。
const HINT_TEXT_SIZE: f32 = 11.5;
/// 説明の左に出すアイコン（リボンと同じ絵）の一辺 [px]。
const HINT_ICON_SIZE: f32 = 20.0;
/// 動的入力オフで、寸法入力に参加中のツールの Tab を押したときの案内。
pub const TAB_NEEDS_DYNAMIC: &str = "長さ・角度の固定は動的入力（F12）がオンのときに使えます";

/// 履歴 1 行の種別。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    /// ユーザーが入力した内容。
    Input,
    /// コマンドからの案内。
    Info,
    /// 聞かれたことへの答え（DIST・ID の値）と、見落とすと困る案内。
    Answer,
    /// 警告。操作は済んだが、そのままにすると困ること。
    Warning,
    /// エラー。
    Error,
}

/// 履歴 1 行。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryLine {
    pub kind: LineKind,
    pub text: String,
}

/// コマンドラインがこのフレームのキー（Enter / Space / Esc / Tab / ↑↓）を扱ってよいか。
///
/// フォーカスが入力欄にあるか、どこにも無いときだけ扱う。それ以外
/// （レイヤ名・コンポーネント名などパネルの入力欄）を編集している間に扱うと、
/// レイヤ名の Space や Enter で実行中のコマンドが進み（空 Enter なら直前の
/// コマンドが再実行され）、Esc でコマンドが中断される。
///
/// 前のフレームのフォーカスも見る。パネルの入力欄で押した Esc は egui が
/// フレームの最初にフォーカスを外すので、このフレームの状態だけだと
/// 「どこにも無い」に見えるため。
fn owns_keys(input: egui::Id, last_frame: Option<egui::Id>, now: Option<egui::Id>) -> bool {
    let ours = |f: Option<egui::Id>| f.is_none_or(|id| id == input);
    ours(last_frame) && ours(now)
}

/// このフレームでユーザーが行った確定操作。
#[derive(Clone, Debug, PartialEq)]
pub enum Submission {
    /// 何も起きていない。
    None,
    /// 文字列が確定された（コマンド名・座標・オプションのいずれか）。
    Text(String),
    /// 空の状態で確定された。直前のコマンドを再実行する合図。
    Empty,
    /// `Esc` が押された。
    Cancel,
    /// 寸法入力の欄で確定された（Issue #20 段階 B）。
    ///
    /// 欠けている欄（`None`）はカーソルから決める。点にするのは基点とカーソルを
    /// 知っている `Session` の仕事。
    Dimension(DimValues),
}

/// コマンド候補の一覧と選択状態。
///
/// 入力が変わるたびに [`Self::update`] で作り直す。
#[derive(Debug, Default)]
struct Suggestions {
    items: Vec<&'static CommandSpec>,
    /// `↑` `↓` で明示的に選ばれている候補。`None` なら未選択。
    ///
    /// 未選択でも `Enter` は候補を実行する（[`Self::effective_index`] 参照）。
    /// これは選択の由来を区別するためだけの状態で、
    /// 「実行されるのはどれか」とは別物。
    selected: Option<usize>,
    /// `Esc` で閉じたときの入力。入力がこれと同じ間は候補を出さない。
    ///
    /// 候補は毎フレーム入力から作り直すので、閉じた状態を覚えておかないと
    /// 次のフレームで同じ候補がまた出る。そうなると `Esc` の 2 回目も
    /// 「候補を閉じる」に化けて、いつまでも中断できない。
    dismissed_for: Option<String>,
}

impl Suggestions {
    /// 入力に合わせて候補を作り直す。
    ///
    /// 候補の顔ぶれが変わったら選択を解除する。選択位置だけ残ると、
    /// 別のコマンドを選んだつもりになる事故が起きる。
    fn update(&mut self, input: &str) {
        if self.dismissed_for.as_deref() == Some(input) {
            self.hide();
            return;
        }
        self.dismissed_for = None;
        let next = tools::suggestions(input);
        let changed = next.len() != self.items.len()
            || next
                .iter()
                .zip(&self.items)
                .any(|(a, b)| !std::ptr::eq(*a, *b));
        if changed {
            self.selected = None;
        }
        self.items = next;
        // 件数が減って選択が範囲外になった場合の保険。
        if self.selected.is_some_and(|i| i >= self.items.len()) {
            self.selected = None;
        }
    }

    /// 候補を片付け、`Esc` で閉じた記憶も捨てる。
    ///
    /// 確定・中断のほか、コマンド実行中（候補を出さない段階）は毎フレーム呼ばれる。
    /// 記憶を残すと、閉じたときと同じ文字列が入力欄に残ったままコマンドが終わったとき、
    /// 候補が出ないことがある（コマンド実行中は [`Self::update`] が呼ばれないため）。
    fn clear(&mut self) {
        self.hide();
        self.dismissed_for = None;
    }

    /// 候補を見えなくする。`Esc` で閉じた記憶は残す。
    fn hide(&mut self) {
        self.items.clear();
        self.selected = None;
    }

    /// `Esc` で閉じる。入力が変わるまで出さない。
    fn dismiss(&mut self, input: &str) {
        self.hide();
        self.dismissed_for = Some(input.to_owned());
    }

    fn is_visible(&self) -> bool {
        !self.items.is_empty()
    }

    /// 選択を上下に動かす。端では未選択へ戻る（一覧から抜けられるように）。
    fn move_selection(&mut self, delta: i32) {
        if self.items.is_empty() {
            return;
        }
        let last = self.items.len() - 1;
        self.selected = match (self.selected, delta) {
            (None, d) if d > 0 => Some(0),
            (None, _) => Some(last),
            (Some(i), d) if d > 0 => (i < last).then_some(i + 1),
            (Some(i), _) => (i > 0).then(|| i - 1),
        };
    }

    /// `Enter` で実際に実行される候補の位置。
    ///
    /// 優先順位:
    ///
    /// 1. `↑` `↓` で明示的に選ばれていればそれ
    /// 2. 入力と完全一致する候補があればそれ
    /// 3. どちらでもなければ先頭候補。ただし、入力が次の 1 点の決め方の言葉（`END` など）で、先頭が
    ///    その場で効くコマンドなら、何も実行しない（`None`）
    ///
    /// **2 を挟むのが肝。** 候補の並び順は「エイリアス完全一致 → 名前の先頭一致 → …」
    /// なので今は 3 でも同じ結果になるが、`COMMANDS` の並びを変えた瞬間に壊れる。
    /// 完全一致を明示的に優先しておけば並び順に依存しない。
    fn effective_index(&self, input: &str) -> Option<usize> {
        if self.items.is_empty() {
            return None;
        }
        if let Some(index) = self.selected {
            return Some(index);
        }
        let upper = input.trim().to_uppercase();
        let exact = self
            .items
            .iter()
            .position(|c| c.name == upper || c.aliases.contains(&upper.as_str()));
        // 点を聞かれているつもりで `END` を打つと、ENDCOMP が走ってコンポーネントの編集が終わる
        // （Issue #117）。聞き返してから効くコマンド（`INS` → INSERT）は、始まっても `Esc` でやめられる。
        let runs_at_once = matches!(self.items[0].kind, CommandKind::Immediate(_));
        if exact.is_none() && runs_at_once && AimChoice::is_word(input) {
            return None;
        }
        Some(exact.unwrap_or(0))
    }

    /// `Enter` で実際に実行される候補の名前。
    fn effective_name(&self, input: &str) -> Option<String> {
        self.items
            .get(self.effective_index(input)?)
            .map(|c| c.name.to_owned())
    }

    /// `Tab` で補完する名前。実行される候補と同じもの。どれも実行されないときは先頭。
    fn completion(&self, input: &str) -> Option<String> {
        let first = || self.items.first().map(|c| c.name.to_owned());
        self.effective_name(input).or_else(first)
    }
}

/// コマンドラインの状態。
#[derive(Debug)]
pub struct CommandLine {
    /// 入力中の文字列。**変換中は未確定文字列を含む**ので、
    /// `composing` が真の間は解釈してはいけない。
    input: String,
    history: VecDeque<HistoryLine>,
    /// 履歴の見せ方。
    view: HistoryView,
    /// `F2` で全部見る窓。
    full_history: FullHistory,
    /// 直前に実行したコマンド名（空 Enter による再実行用）。
    last_command: Option<String>,
    /// IME で変換中か。
    composing: bool,
    /// 次に入力欄を描くとき、キャレットを末尾へ動かす。
    ///
    /// Tab 補完はバッファを外から書き換えるので、`TextEdit` のキャレットは
    /// 補完前の位置（`L` の直後）に残る。そのまま打つと `LZINE` になる。
    caret_to_end: bool,
    /// 前のフレームの [`Self::begin_frame`] の時点でフォーカスを持っていた部品。
    ///
    /// パネルの入力欄で Esc を押すと、egui はフレームの最初にフォーカスを外す。
    /// その時点の状態だけを見ると「誰もフォーカスを持っていない」になり、
    /// Esc をコマンドラインが拾って実行中のコマンドを中断してしまう。
    focused_last_frame: Option<egui::Id>,
    /// このフレームでモーダルが出ているか。[`Self::begin_frame`] で写す。
    modal_open: bool,
    /// 打ちかけの文字があるときの `Esc` が、文字だけを消すか（[`Self::set_escape_clears`]）。
    escape_clears: bool,
    /// いまの段階で、始めから入れてある文字（[`Self::offer_text`]）。無ければ空。
    given: String,
    /// このフレームのキーの持ち主がコマンドラインか（[`Self::owns_keys`]）。[`Self::begin_frame`] で決める。
    keys_owned: bool,
    /// コマンド候補。
    suggestions: Suggestions,
    /// [`Self::begin_frame`] で消費したキーが表す確定操作。
    /// [`Self::finish_frame`] で中身を詰めて返す。
    pending: Option<Submission>,
    /// 直前に `Enter` で決めた、数値の文字（[`Self::take_entered_number`]）。
    entered_number: Option<String>,
    /// カーソル横の動的入力の状態。
    dynamic: DynamicInput,
    /// カーソル横に出す直近のエラー。
    recent_error: Option<RecentError>,
    /// 入力欄のそばに出し続ける知らせ（[`Self::set_note`]）。
    note: Option<String>,
    /// 入力欄のそばに出す、打ちかけの式の答え（[`Self::set_answer`]）。
    answer: Option<String>,
    /// 寸法入力（長さ・角度の欄）の状態。
    dim: DimensionInput,
    /// [`Self::begin_frame`] で図面への操作として奪ったキー（[`Self::next_drawing_key`]）。
    drawing_keys: DrawingKeys,
    /// 打ちかけの文字があって、図形に効かせなかったコピー・切り取り（[`Self::take_refused_copy`]）。
    refused_copy: Option<DrawingKey>,
    /// 動的入力のそばのヒント（Issue #27）。
    hint: HintView,
    /// プロンプトに書ききれない選択肢（[`Self::set_choices`]）。
    more_choices: &'static [(&'static str, &'static str)],
    /// 画面下の選択肢を押せるか（[`Self::set_choices`]）。
    choices_pressable: bool,
    /// `Enter` は図面の上でだけ効くか（[`Self::set_choices`]）。
    enter_on_canvas: bool,
    /// 最後に押した選択肢。段階が替わっても、同じ所に別のものが来ないように並べる。
    pressed_choice: Option<options::Pressed>,
    /// 直近に描いた選択肢のボタンと、その場所。並べ方のテストに使う。
    #[cfg(test)]
    pub(crate) drawn_choices: Vec<(options::Choice, egui::Rect)>,
    /// 次に入力欄を描くとき、文字の取り消しで戻れる先を捨てる（[`Self::offer_text`]）。
    forget_typing: bool,
    /// 直近に描いた入力欄の矩形。
    input_rect: Option<egui::Rect>,
    /// 直近に描いたカーソル横の枠（`Area`）の矩形（テスト用）。
    #[cfg(test)]
    floating_rect: Option<egui::Rect>,
    /// このフレームで見せた付属の表示（テスト用）。出さなかったフレームは `None`。
    #[cfg(test)]
    attached_shown: Option<ShownAttached>,
}

/// 動的入力のそばのヒント（Issue #27、ADR-0048）の状態。
#[derive(Debug)]
struct HintView {
    /// オンか。既定はオン（お試し）。ステータスバーの `HINT` で切り替える。
    enabled: bool,
    /// 実行中のコマンドの段階と作図補助の状態（[`CommandLine::set_hint_stage`]）。
    stage: Option<(actions::Stage, actions::Assists)>,
    /// 前のフレームでヒントを置いた側。出していなければ `None`（[`hint::place_hint`]）。
    side: Option<hint::HintSide>,
    /// カーソルのそばに描いた値の矩形（[`CommandLine::set_cursor_label`]）。
    label: Option<egui::Rect>,
    // 前のフレームの中身や大きさは持たない。大きさは毎フレーム、見えない `Area` で測り直す
    // （[`SideArea::show`]）。なので動的入力をオフにしたフレーム（`show_floating` が
    // 早めに戻る）にも、片付けるべき状態が残らない。段階 2 で中身の種類が増えても同じ。
    /// このフレームで見せたヒント（テスト用）。出さなかったフレームは `None`。
    #[cfg(test)]
    shown: Option<ShownHint>,
}

/// このフレームで見せたヒント（テスト用）。
#[cfg(test)]
#[derive(Clone, Debug)]
pub struct ShownHint {
    pub hint: Hint,
    pub area: ShownArea,
}

/// このフレームで見せた付属の表示（コマンド候補とエラーの行。テスト用）。
#[cfg(test)]
#[derive(Clone, Debug)]
pub struct ShownAttached {
    /// コマンド候補の一覧があるか。
    pub suggestions: bool,
    /// エラーの行があるか。
    pub error: bool,
    /// 出し続ける知らせの行。
    pub note: Option<String>,
    /// 打ちかけの式の答えの行。
    pub answer: Option<String>,
    pub area: ShownArea,
}

/// カーソル横に出す直近のエラー。
#[derive(Debug)]
struct RecentError {
    text: String,
    /// エラーか警告。色が変わる。
    kind: LineKind,
    /// 最初に表示した時刻（`egui::InputState::time`）。
    ///
    /// [`CommandLine::error`] は時刻を知らない場所からも呼ばれるので、
    /// 描画の側で初めて見たときに埋める。
    shown_at: Option<f64>,
}

/// 寸法入力（Issue #20 段階 B）の状態。
#[derive(Debug, Default)]
pub(crate) struct DimensionInput {
    /// フレームの最初の時点で、寸法入力に参加しているツールの基点。
    /// キー（Tab / Esc / Enter）の扱いを決めるのに使う。
    base: Option<Point2>,
    /// 欄の見せ方（「長さ」「角度」か「半径」だけか）。
    kind: DimKind,
    /// 入力中の欄と固定した値。
    state: DimState,
    /// 直前のフレームで欄を出したか。
    ///
    /// 変換中はバッファに未確定文字列が入っていて分類できない（ADR-0002）ので、
    /// 変換が始まる前の見た目を保つ。見た目が切り替わると入力欄が動き、
    /// 入力欄に付いて出る IME の候補ウィンドウが跳ねる（ADR-0034 決定 4）。
    fields_shown: bool,
}

/// カーソル横の動的入力（Issue #20 段階 A）の状態。
#[derive(Debug)]
struct DynamicInput {
    /// オンか。既定はオン。F12 / ステータスバーで切り替える。
    enabled: bool,
    /// このフレームの描画に使うオン/オフ。
    ///
    /// [`CommandLine::begin_frame`] で `enabled` を写し、フレームの途中では変えない。
    /// F12 やステータスバーで途中に切り替わると、画面下とカーソル横の両方に
    /// 入力欄を描いて（または両方とも描かずに）確定操作を二重に処理しかねないため。
    frame_enabled: bool,
    /// 基準にするマウス位置。キャンバスの外にいる間は最後の位置のまま。
    anchor: Option<egui::Pos2>,
    /// 直前のフレームで置いた位置。変換が始まったときの固定先になる。
    previous: Option<Point>,
    /// 変換中に固定している位置。
    frozen: Option<Point>,
}

impl Default for CommandLine {
    fn default() -> Self {
        Self::new()
    }
}

impl CommandLine {
    /// 空の状態で作る。
    #[must_use]
    pub fn new() -> Self {
        Self {
            input: String::new(),
            history: VecDeque::new(),
            view: HistoryView::default(),
            full_history: FullHistory::default(),
            last_command: None,
            composing: false,
            caret_to_end: false,
            focused_last_frame: None,
            modal_open: false,
            keys_owned: false,
            suggestions: Suggestions::default(),
            pending: None,
            entered_number: None,
            dynamic: DynamicInput {
                enabled: true,
                frame_enabled: true,
                anchor: None,
                previous: None,
                frozen: None,
            },
            recent_error: None,
            note: None,
            answer: None,
            dim: DimensionInput::default(),
            drawing_keys: DrawingKeys::default(),
            refused_copy: None,
            escape_clears: false,
            given: String::new(),
            hint: HintView {
                enabled: true,
                stage: None,
                side: None,
                label: None,
                #[cfg(test)]
                shown: None,
            },
            more_choices: &[],
            choices_pressable: true,
            enter_on_canvas: false,
            pressed_choice: None,
            #[cfg(test)]
            drawn_choices: Vec::new(),
            forget_typing: false,
            input_rect: None,
            #[cfg(test)]
            floating_rect: None,
            #[cfg(test)]
            attached_shown: None,
        }
    }

    /// 直前に実行したコマンド名。
    #[must_use]
    pub fn last_command(&self) -> Option<&str> {
        self.last_command.as_deref()
    }

    /// 直前のコマンド名を覚える。
    pub fn remember_command(&mut self, name: impl Into<String>) {
        self.last_command = Some(name.into());
    }

    /// 履歴へ 1 行足す。
    pub fn push_line(&mut self, kind: LineKind, text: impl Into<String>) {
        self.history.push_back(HistoryLine {
            kind,
            text: text.into(),
        });
        self.view.line_added();
        while self.history.len() > HISTORY_LIMIT {
            self.history.pop_front();
        }
    }

    /// 案内を表示する。
    pub fn info(&mut self, text: impl Into<String>) {
        self.push_line(LineKind::Info, text);
    }

    /// 警告を表示する。
    pub fn warn(&mut self, text: impl Into<String>) {
        self.push_line(LineKind::Warning, text);
    }

    /// 警告を表示する。同じ警告が履歴にもうあれば、増やさずに、いちばん下へ移す。
    pub fn warn_moving_down(&mut self, text: String) {
        self.retract_warning(&text);
        self.warn(text);
    }

    /// 入力欄に打ちかけの数値（計算した値も）。数値でなければ `None`。変換中の文字列は、まだ何を打つか決まっていない。
    #[must_use]
    pub fn typed_number(&self) -> Option<f64> {
        if self.composing {
            return None;
        }
        calc::number(&self.input)
    }

    /// 入力欄に打ちかけの文字。変換中は、まだ何を打つか決まっていないので `None`。
    #[must_use]
    pub fn typed_text(&self) -> Option<&str> {
        (!self.composing).then_some(self.input.as_str())
    }

    /// 入力欄のそばに出す、打ちかけの式の答え（`1110`）を決める。描く前に毎フレーム呼ぶ。
    pub fn set_answer(&mut self, answer: Option<String>) {
        self.answer = answer;
    }

    /// 寸法入力の欄に打った式と答えを、履歴に残す。式でなければ何もしない。
    fn tell_field_answer(&mut self) {
        if let Some(Ok(answer)) = calc::answer(&self.input) {
            let name = self.dim.kind.name(self.dim.state.field);
            self.info(answer_line(Some(name), &self.input, &answer));
        }
    }

    /// 出した警告を取り下げる（履歴から消す）。
    pub fn retract_warning(&mut self, text: &str) {
        let kind = LineKind::Warning;
        let settled = self.history.len().saturating_sub(self.view.fresh());
        let mut index = 0;
        self.history.retain(|l| {
            let gone = l.kind == kind && l.text == text;
            if gone && index >= settled {
                self.view.fresh_line_removed();
            }
            index += 1;
            !gone
        });
    }

    /// エラーを表示する。
    ///
    /// 履歴には必ず残す。動的入力がオンならカーソル横にも数秒出す。
    pub fn error(&mut self, text: impl Into<String>) {
        self.tell_near_cursor(LineKind::Error, text.into());
    }

    /// 警告を、[`Self::error`] と同じようにカーソル横にも出す。
    pub fn warn_near_cursor(&mut self, text: impl Into<String>) {
        self.tell_near_cursor(LineKind::Warning, text.into());
    }

    fn tell_near_cursor(&mut self, kind: LineKind, text: String) {
        self.recent_error = Some(RecentError {
            text: text.clone(),
            kind,
            shown_at: None,
        });
        self.push_line(kind, text);
    }

    /// 履歴の最後に同じエラーが 2 行並んでいたら、1 行にする（カーソル横に出ているものはそのまま）。
    pub fn merge_repeated_error(&mut self) {
        let mut newest = self.history.iter().rev();
        let last = newest.next().filter(|l| l.kind == LineKind::Error);
        if last.is_some() && last == newest.next() {
            self.history.pop_back();
            self.view.fresh_line_removed();
        }
    }

    /// カーソル横のエラーを下げる（履歴には残る）。次の操作へ移って、いまの案内と食い違うときに呼ぶ。
    ///
    /// この後に新しいエラーを出せば、それが改めて出る。
    pub fn dismiss_error(&mut self) {
        self.recent_error = None;
    }

    /// 時刻 `now` にカーソル横に出ているエラーか警告。
    #[must_use]
    pub fn error_beside_cursor(&self, now: f64) -> Option<&str> {
        let recent = self.recent_error.as_ref();
        let recent = recent.filter(|_| self.dynamic.frame_enabled)?;
        dynamic::error_remaining(recent.shown_at.unwrap_or(now), now)?;
        Some(&recent.text)
    }

    /// いまの操作を断ったか（[`Self::dismiss_error`] の後に、エラーを出したか）。
    #[must_use]
    pub fn is_refused(&self) -> bool {
        let last = self.recent_error.as_ref();
        last.is_some_and(|e| e.kind == LineKind::Error)
    }

    /// いまの操作を、カーソルが作図領域の上に無いので断ったか。
    #[must_use]
    pub fn lacks_cursor(&self) -> bool {
        let last = self.recent_error.as_ref();
        last.is_some_and(|e| e.text.contains(dimension::NEEDS_CURSOR))
    }

    /// 動的入力（カーソル横の入力欄）がオンか。
    #[must_use]
    pub fn is_dynamic(&self) -> bool {
        self.dynamic.enabled
    }

    /// 動的入力のオン/オフを切り替え、切り替え後の状態を返す。
    ///
    /// 描く場所が変わるのは次のフレームから（[`DynamicInput::frame_enabled`]）。
    pub fn toggle_dynamic(&mut self) -> bool {
        self.dynamic.enabled = !self.dynamic.enabled;
        self.dynamic.enabled
    }

    /// 動的入力とヒントのオン/オフを決める（起動時に前の状態へ戻す）。
    pub fn set_assists(&mut self, dynamic: bool, hint: bool) {
        self.dynamic.enabled = dynamic;
        self.dynamic.frame_enabled = dynamic;
        self.hint.enabled = hint;
    }

    /// ヒント（動的入力のそばの説明）がオンか。
    #[must_use]
    pub fn is_hint_enabled(&self) -> bool {
        self.hint.enabled
    }

    /// ヒントのオン/オフを切り替え、切り替え後の状態を返す。
    pub fn toggle_hint(&mut self) -> bool {
        self.hint.enabled = !self.hint.enabled;
        self.hint.enabled
    }

    /// カーソル横の基準にするマウス位置を伝える。キャンバス上にあるときだけ呼ぶ。
    pub fn set_cursor_anchor(&mut self, pos: egui::Pos2) {
        self.dynamic.anchor = Some(pos);
    }

    /// 打ちかけの文字を取り出し、入力欄を空にする。変換中に呼んではいけない（ADR-0002）。
    pub fn take_input(&mut self) -> String {
        self.given.clear();
        std::mem::take(&mut self.input)
    }

    /// 段階の始めに、直してもらう文字を入れる。続けて打つと、その後ろに足される。
    ///
    /// 打った文字ではないので、変えていなければ `Esc` はそのままやめ、変えてあればこの文字に戻す。
    /// 空にすると、続く `Enter` が「文字を消す」になってしまう。
    pub fn offer_text(&mut self, text: String) {
        self.given.clone_from(&text);
        self.put_back(text);
        self.forget_typing = true;
    }

    /// 断った入力を、打ち直せるように戻す。
    pub fn put_back(&mut self, text: String) {
        self.input = text;
        self.caret_to_end = true;
    }

    /// 直前の確定で決めた文字が数値（計算できる式も）なら、その文字を取り出す。断ったときに戻すため。
    pub fn take_entered_number(&mut self) -> Option<String> {
        self.entered_number.take()
    }

    /// 入力欄を空にする。始めから入れてある文字も忘れる。
    pub fn clear_input(&mut self) {
        self.input.clear();
        self.given.clear();
    }

    /// 始めから入れてある文字を変えてあるか。
    fn has_changed_given(&self) -> bool {
        !self.given.is_empty() && self.input != self.given
    }

    /// 打ちかけの文字があるか。始めから入れてある文字のままなら、打っていない。
    #[must_use]
    pub fn is_half_typed(&self) -> bool {
        self.has_input() && (self.given.is_empty() || self.has_changed_given())
    }

    /// 寸法入力に参加しているツールの基点を伝える。[`Self::begin_frame`] の前に毎フレーム呼ぶ。
    ///
    /// 基点が変わったら（ツールが次の点へ進んだ・終わった・別のツールになった）
    /// 固定を外す。前の点で固定した長さが次の線分に残ると、気づかずに使ってしまう。
    /// 欄の見せ方 `kind`（「半径」だけ、など）が変わったときも外す。
    pub fn set_dimension_base(&mut self, base: Option<Point2>, kind: DimKind) {
        if self.dim.base != base || self.dim.kind != kind {
            self.dim.state.start(kind);
        }
        self.dim.base = base;
        self.dim.kind = kind;
    }

    /// このフレームで奪った図面への操作のキーを、押した順に 1 つ取り出す（[`keys`]）。
    ///
    /// 確定（[`Self::finish_frame`]）より前に、無くなるまで呼ぶこと。
    pub fn next_drawing_key(&mut self) -> Option<DrawingKey> {
        self.drawing_keys.next()
    }

    /// 最後に取り出した図面への操作のキーが、押し続けの繰り返しか。
    pub fn is_key_repeat(&self) -> bool {
        self.drawing_keys.is_repeat()
    }

    /// このフレームで、打ちかけの文字があるために何もしなかったコピー・切り取り。
    pub fn take_refused_copy(&mut self) -> Option<DrawingKey> {
        self.refused_copy.take()
    }

    /// 押し続けているキーの繰り返しを止める。離して押し直すまで図面へは渡さない。
    pub fn stop_key_repeat(&mut self) {
        self.drawing_keys.stop_repeat();
    }

    /// 寸法入力の固定を外し、長さの欄へ戻す。
    ///
    /// ツールが点を受け取ったときに呼ぶ。COPY のように基点が変わらないまま
    /// 次の点へ進むツールがあるので、基点の変化だけでは足りない。
    pub fn reset_dimension(&mut self) {
        self.dim.state.reset();
    }

    /// 固定した長さ・角度を、ツールの基点ごと取り上げる（[`Self::restore_dimension`] で戻す）。
    pub(crate) fn hold_dimension(&mut self) -> DimensionInput {
        std::mem::take(&mut self.dim)
    }

    /// 取り上げておいた固定を戻す。
    pub(crate) fn restore_dimension(&mut self, held: DimensionInput) {
        self.dim = held;
    }

    /// このフレームで寸法入力の欄を扱うか（キーの扱いを決める）。
    fn dimension_active(&self) -> bool {
        self.dynamic.frame_enabled && self.dim.base.is_some()
    }

    /// 寸法入力の欄が出ているか。変換中は直前の見た目を保つ。
    fn fields_visible(&self, participating: bool) -> bool {
        if self.composing {
            return participating && self.dynamic.frame_enabled && self.dim.fields_shown;
        }
        dimension::shows_fields(
            participating,
            self.dynamic.frame_enabled,
            dimension::classify(&self.input),
        )
    }

    /// ラバーバンドとクリックに効かせる固定値。欄が出ていて固定があるときだけ `Some`。
    #[must_use]
    pub fn dimension_locks(&self) -> Option<DimValues> {
        let locks = self.dim.state.locks;
        (self.fields_visible(self.dim.base.is_some()) && !locks.is_empty()).then_some(locks)
    }

    /// ラバーバンドとクリックに効かせる値。固定した値に、打ちかけの数値を重ねる（`Tab` で固定したのと
    /// 同じに扱う）。`Enter` で決まる値と同じなので、見えている形・クリック・`Enter` がそろう。
    ///
    /// 欄が出ていなければ（動的入力がオフ）、打ちかけの数値は `kind` のはじめの欄の値とみなす
    /// （直接距離入力と同じ）。変換中の文字は読まない（ADR-0002）。
    #[must_use]
    pub fn dimension_values(&self, kind: DimKind) -> Option<DimValues> {
        if self.composing {
            return self.dimension_locks();
        }
        let buffer = dimension::classify(&self.input);
        if self.fields_visible(self.dim.base.is_some()) {
            let typed = self.dim.state.enter_values(buffer);
            return typed.or_else(|| self.dimension_locks());
        }
        match buffer {
            dimension::BufferKind::Number(v) => {
                Some(DimValues::default().with(kind.fields()[0], v))
            }
            _ => None,
        }
    }

    /// 寸法入力の打ちかけの数値を、クリックで使った。式なら答えを履歴に残し、入力欄を空にする。
    pub fn use_dimension_input(&mut self) {
        self.tell_field_answer();
        self.clear_input();
    }

    /// 打ちかけの文字があるときの `Esc` が、コマンドをやめる代わりに、文字だけを消す
    /// （始めから入れてある文字があれば、それに戻す）か。[`Self::begin_frame`] の前に毎フレーム伝える。
    pub fn set_escape_clears(&mut self, clears: bool) {
        self.escape_clears = clears;
    }

    /// 寸法入力で入力中の欄（テスト用）。
    #[cfg(test)]
    pub fn dimension_field(&self) -> dimension::Field {
        self.dim.state.field
    }

    /// 履歴（古い順）。
    pub fn history(&self) -> impl Iterator<Item = &HistoryLine> {
        self.history.iter()
    }

    /// このフレームの IME イベントを反映する。
    ///
    /// `TextEdit` を描画する前に呼ぶこと。入力欄が持ち主のとき（[`owns_keys`]）だけ呼ぶ。
    fn track_ime(&mut self, ctx: &egui::Context) {
        ctx.input(|i| {
            for ev in &i.events {
                if let egui::Event::Ime(ime) = ev {
                    match ime {
                        // 空の Preedit は変換の取り消しを意味する。
                        egui::ImeEvent::Preedit { text, .. } => self.composing = !text.is_empty(),
                        egui::ImeEvent::Commit(_) => self.composing = false,
                        _ => {}
                    }
                }
            }
        });
    }

    /// フレームの最初に呼ぶ。IME の状態を追い、キー入力を消費する。
    ///
    /// **入力欄（`TextEdit`）を描くより前に呼ぶこと。** 候補の操作キーや
    /// `Enter` を先に奪わないと、`TextEdit` にカーソル移動や確定として取られる。
    ///
    /// 確定操作はここでは決めず、入力欄を描いたあとの [`Self::finish_frame`] で決める。
    /// 同じフレームで打たれた文字が入力欄に入ってから確定させるため
    /// （分ける前の `show` と同じ順序）。
    ///
    /// - `allow_suggestions` … コマンド候補を出してよいか。
    ///   ツール実行中や選択待ち中は座標やオプションを打っている段階なので `false` を渡す
    /// - `modal_open` … モーダル（未保存確認・ファイルダイアログ待ち）が出ているか。出ている間、キーと IME の
    ///   持ち主はモーダルで、コマンドラインは扱わない（Issue #24）。モーダルのボタンに
    ///   フォーカスが無いと、フォーカスだけでは「誰も持っていない」に見えるため
    /// - `raw_text` … 文章（寸法の文字・名前・式）を打ってもらっている段階か。変換を決めた `Enter` は、確定
    ///   （`Commit`）と同じフレームに届くことがある。文章はまだ続くので、変換だけのものとする（[`Ime`]）
    pub fn begin_frame(
        &mut self,
        ctx: &egui::Context,
        allow_suggestions: bool,
        modal_open: bool,
        raw_text: bool,
    ) {
        self.dynamic.frame_enabled = self.dynamic.enabled;
        #[cfg(test)]
        {
            self.hint.shown = None;
            self.floating_rect = None;
            self.attached_shown = None;
        }
        let now = ctx.input(|i| i.time);
        if let Some(e) = &mut self.recent_error {
            e.shown_at.get_or_insert(now);
        }
        let focused = ctx.memory(|m| m.focused());
        self.modal_open = modal_open;
        let owns_keys =
            !modal_open && owns_keys(egui::Id::new(INPUT_ID), self.focused_last_frame, focused);
        self.focused_last_frame = focused;
        self.keys_owned = owns_keys;

        // IME のイベントもキーと同じく、入力欄が持ち主のときだけ拾う。パネルの入力欄で
        // 変換していると、そちら宛ての Preedit でコマンドラインまで「変換中」になり、
        // カーソル横に `[変換中]` が出て位置が固定され、キーも候補も止まっていた。
        // 持ち主でなくなったら変換中も終える。変換の途中でパネルへ移ると、確定・取り消しは
        // パネルへ届くので、ここで落とさないと立ちっぱなしになる。
        let is_ime_key = raw_text && ctx.input(|i| Ime::read(&i.events, self.composing).has_keys);
        if owns_keys {
            self.track_ime(ctx);
        } else {
            self.composing = false;
        }
        self.refresh_suggestions(allow_suggestions);

        // 図面への操作のキー（Ctrl+A / Ctrl+Z / Ctrl+Y / Delete）。奪う規則は `keys` の説明。
        // 確定（下の Enter）とは別に積むので、同じフレームの Enter を取りこぼさない。
        let accept = owns_keys && !self.composing && self.input.is_empty();
        let text_selected = crate::clipboard::is_text_selected(ctx);
        ctx.input_mut(|i| self.drawing_keys.collect(i, accept, text_selected));
        // 欄の文字を選んでいなければ、欄のコピーにもならず、何も起きない。
        let has_range = || {
            let id = egui::Id::new(INPUT_ID);
            let state = egui::text_edit::TextEditState::load(ctx, id);
            let range = state.and_then(|state| state.cursor.char_range());
            range.is_some_and(|range| !range.is_empty())
        };
        let is_half_typed = owns_keys && !self.composing && !self.input.is_empty();
        self.refused_copy = ctx
            .input(|i| {
                i.events.iter().find_map(|event| match event {
                    egui::Event::Copy => Some(DrawingKey::Copy),
                    egui::Event::Cut => Some(DrawingKey::Cut),
                    _ => None,
                })
            })
            .filter(|_| is_half_typed && !text_selected && !has_range());

        // 変換中はキーを一切奪わない。IME に確定させるのが先。
        // 候補の操作キーもこのブロックの中にあるので、変換中は自動的に無効になる。
        // パネルの入力欄を編集している間も奪わない（Issue #22）。
        let pending = if self.composing || !owns_keys {
            None
        } else if is_ime_key {
            // 入力欄にも渡さない。1 行の欄は `Enter` でフォーカスを手放す。
            ctx.input_mut(|i| {
                i.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
                i.consume_key(egui::Modifiers::NONE, egui::Key::Escape);
            });
            None
        } else {
            ctx.input_mut(|i| self.consume_keys(i))
        };
        self.pending = pending;
    }

    /// このフレームで動的入力がオンか（描く場所の判断に使う）。
    #[must_use]
    pub fn frame_is_dynamic(&self) -> bool {
        self.dynamic.frame_enabled
    }

    /// 画面下のコマンドラインを描く。
    ///
    /// - 動的入力がオフ … 履歴・候補・プロンプト・入力欄（従来どおり）
    /// - 動的入力がオン … 履歴と、読み取り専用のプロンプト 1 行だけ。
    ///   入力欄と候補はカーソル横（[`Self::show_floating`]）に出る
    ///
    /// `prompt` … 実行中コマンドの案内（例: `線分の始点を指定:`）。
    /// `room` … 履歴に使ってよい高さ [px]
    ///
    /// プロンプトの選択肢が押されたら返す（[`options`]）。
    pub fn show_bottom(
        &mut self,
        ui: &mut egui::Ui,
        prompt: &str,
        room: f32,
    ) -> Option<options::Act> {
        self.show_history(ui, room);
        if self.dynamic.frame_enabled {
            // プロンプトは下にも残す。カーソル横を見落としても、履歴の続きとして読める。
            let row = ui.horizontal(|ui| {
                ui.set_min_height(input_row_height(ui));
                let pressed = self.show_prompt(ui, prompt, true);
                let note = egui::RichText::new("（入力はカーソル横  F12 で切替）").small();
                let note = egui::Label::new(note.weak()).truncate();
                ui.add(note);
                pressed
            });
            return row.inner;
        }
        self.show_suggestions(ui);

        let row = ui.horizontal(|ui| {
            ui.set_min_height(input_row_height(ui));
            let pressed = self.show_prompt(ui, prompt, false);
            if let Some(note) = &self.note {
                ui.colored_label(NOTE_COLOR, egui::RichText::new(note).monospace());
            }
            self.show_input(ui, f32::INFINITY, None);
            self.show_composing_badge(ui);
            pressed
        });
        row.inner
    }

    /// 画面下の入力欄に、打ちかけの式の答えを、打った文字に続けて薄く重ねる（動的入力がオフのとき）。
    ///
    /// 欄の大きさは変えない。欄が動くと、日本語入力の候補の窓が跳ねる（ADR-0034 決定 4）。
    pub fn show_answer_below(&self, ui: &egui::Ui) {
        let answer = self.answer.as_ref().filter(|_| !self.composing);
        let (Some(answer), Some(field)) = (answer, self.input_rect) else {
            return;
        };
        let font = egui::TextStyle::Monospace.resolve(ui.style());
        let color = ui.visuals().strong_text_color();
        let painter = ui.painter();
        let lay = |text: String| painter.layout_no_wrap(text, font.clone(), color);
        let typed = lay(self.input.clone()).size().x;
        let answer = lay(format!("  = {answer}"));
        let at = egui::pos2(
            field.left() + INPUT_MARGIN.leftf() + typed,
            field.center().y - answer.size().y / 2.0,
        );
        if at.x + answer.size().x > field.right() {
            return; // 重ねると、いま打っている文字が隠れる。
        }
        painter.galley(at, answer, color);
    }

    /// 入力欄のそばか中に出す、打ちかけの式の答え（テスト用）。
    #[cfg(test)]
    pub fn answer(&self) -> Option<&str> {
        self.answer.as_deref()
    }

    /// `Enter` が、空の `Enter` の意味（`<Enter で終了>`）でなく、打った文字か固定した値で決めるか。
    fn enter_confirms(&self) -> bool {
        let values = || {
            let buffer = dimension::classify(&self.input);
            self.dimension_active() && self.dim.state.enter_values(buffer).is_some()
        };
        !self.composing && (self.has_input() || values())
    }

    /// 画面下の入力欄の右の端に、変換中の印を重ねる。変換中は確定処理を止めているので、それを見せる。
    ///
    /// 欄の場所も大きさも変えない。欄が動くと、日本語入力の候補の窓が跳ねる（ADR-0034 決定 4）。
    fn show_composing_badge(&self, ui: &egui::Ui) {
        let (true, Some(field)) = (self.composing, self.input_rect) else {
            return;
        };
        let font = egui::TextStyle::Monospace.resolve(ui.style());
        let painter = ui.painter();
        let lay =
            |text: &str| painter.layout_no_wrap(text.to_owned(), font.clone(), COMPOSING_COLOR);
        // 幅を測るだけで、文字は解釈しない（ADR-0002）。
        let typed = lay(&self.input).size().x;
        let badge = lay(COMPOSING_BADGE);
        let size = badge.size();
        let at = egui::pos2(
            field.right() - INPUT_MARGIN.rightf() - size.x,
            field.center().y - size.y / 2.0,
        );
        if field.left() + INPUT_MARGIN.leftf() + typed > at.x {
            return; // 重ねると、いま打っている文字が隠れる。
        }
        painter.galley(at, badge, COMPOSING_COLOR);
    }

    /// 入力欄を描く。**バッファも `TextEdit` の ID も 1 つだけ。**
    ///
    /// ID を固定しておくと、描く場所（画面下 / カーソル横）を切り替えても
    /// フォーカスとキャレットの位置が引き継がれる。
    ///
    /// `hint` … 空のときに薄く出す文字（寸法入力のライブ値・固定値）。
    fn show_input(&mut self, ui: &mut egui::Ui, width: f32, hint: Option<&str>) {
        let id = egui::Id::new(INPUT_ID);
        // 空の欄からは、文字の取り消しで前に戻れないようにする。`TextEdit` は確定して空にした後も
        // 前の文字を覚えていて、打ちかけの文字を Ctrl+Z で消そうとすると、確定済みの `0,0` や
        // `LINE` が順に出てくる。空の欄の Ctrl+Z は図面の取り消しなので、戻る先は要らない（ADR-0052）。
        //
        // 始めから入れてある文字も、その前（空の欄や、前のコマンドで打った文字）へは戻さない。
        if std::mem::take(&mut self.forget_typing) || self.input.is_empty() {
            if let Some(mut state) = egui::text_edit::TextEditState::load(ui.ctx(), id) {
                state.clear_undoer();
                state.store(ui.ctx(), id);
            }
        }
        if std::mem::take(&mut self.caret_to_end) {
            let mut state = egui::text_edit::TextEditState::load(ui.ctx(), id).unwrap_or_default();
            let end = egui::text::CCursor::new(self.input.chars().count());
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::one(end)));
            state.store(ui.ctx(), id);
        }
        let mut edit = egui::TextEdit::singleline(&mut self.input);
        if let Some(hint) = hint {
            edit = edit.hint_text(egui::RichText::new(hint).monospace());
        }
        let response = ui.add(
            edit.id(id)
                // Tab・矢印・Esc はコマンドラインが自分で扱うキーなので、egui の
                // フォーカス移動に使わせない（Issue #22）。既定では Tab が
                // 「次の部品へ移る」として先に処理され、補完の直後にフォーカスが外れて
                // 続けて打った文字が消えていた。候補が無いときの Tab も、入力欄から
                // 出ていかないほうがよい（打ち間違いで入力先が変わると気づきにくい）。
                .event_filter(egui::EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                })
                .desired_width(width)
                .margin(INPUT_MARGIN)
                // モーダルが出ている間は文字も受けない（Issue #24）。キー（Enter / Esc / Space）は
                // `begin_frame` で奪わないが、文字は入力欄がフォーカスを持ったままだと入ってしまう。
                // 描くのはやめない（描かないとフォーカスの扱いが変わる）。
                .interactive(!self.modal_open)
                .font(egui::TextStyle::Monospace),
        );
        self.input_rect = Some(response.rect);
        // 打ち直し始めたら、前の断りはもう当てはまらない。変換中はまだ何を打つか決まっていないので残す。
        if response.changed() && !self.composing && self.is_refused() {
            self.dismiss_error();
        }
        // キー入力が常にコマンドラインへ流れるよう、他に入力先が無ければ
        // 毎フレーム自分にフォーカスを戻す。
        // モーダルが出ている間は取り直さない（モーダルのボタンにフォーカスを渡すため。Issue #24）。
        if !self.modal_open && ui.memory(|m| m.focused().is_none()) {
            response.request_focus();
        }
    }

    /// 直近に描いた入力欄の矩形（テスト用）。
    #[cfg(test)]
    pub fn input_rect(&self) -> Option<egui::Rect> {
        self.input_rect
    }

    /// 入力欄の中身。変換中は未確定の文字を含むので、解釈する前に [`Self::is_composing`] を見ること
    /// （ADR-0002）。
    #[must_use]
    pub fn input(&self) -> &str {
        &self.input
    }

    /// 入力欄に打ちかけの文字を入れる（テスト用）。
    #[cfg(test)]
    pub fn set_input_for_test(&mut self, text: &str) {
        text.clone_into(&mut self.input);
    }

    /// このフレームのキーの持ち主がコマンドラインか。
    ///
    /// 入力欄にフォーカスがあるか、どこにも無いときだけ真（モーダルが出ている間は偽）。
    /// パネルの入力欄を編集している間は偽になる（ADR-0035）。Ctrl+1 のように、コマンドライン以外が
    /// 拾うショートカットも同じ規則に従うために公開している。[`Self::begin_frame`] の後に使うこと。
    #[must_use]
    pub fn owns_keys(&self) -> bool {
        self.keys_owned
    }

    /// コマンドラインの入力欄で変換中か。
    ///
    /// 変換中はバッファに未確定の文字列が入っているので、外から触ってはいけない（ADR-0002）。
    /// リボンのボタンはこれを見て、変換中なら押されても何もしない。
    #[must_use]
    pub fn is_composing(&self) -> bool {
        self.composing
    }

    /// コマンド候補が出ているか（テスト用）。
    #[cfg(test)]
    pub fn suggestions_visible(&self) -> bool {
        self.suggestions.is_visible()
    }

    /// カーソル横の枠の、基準のカーソル位置・置き場所・大きさ。
    fn floating_place(&self, ctx: &egui::Context, canvas: egui::Rect) -> (Point, Point, Size) {
        // 大きさは前フレームの実寸を使う。中身で大きさが変わるので、このフレームの
        // 大きさは描き終わるまで分からない。
        let size = ctx
            .memory(|m| m.area_rect(egui::Id::new(DYN_AREA_ID)))
            .map_or(DYN_SIZE_ESTIMATE, |r| Size {
                w: r.width(),
                h: r.height(),
            });
        let bounds = Bounds {
            left: canvas.left(),
            top: canvas.top(),
            right: canvas.right(),
            bottom: canvas.bottom(),
        };
        let anchor = self
            .dynamic
            .anchor
            .map_or_else(|| bounds.center(), |p| Point { x: p.x, y: p.y });
        (anchor, dynamic::place(anchor, size, bounds), size)
    }

    /// このフレームでカーソル横の枠を出す所。枠はキャンバスより後に描くので、キャンバスに描く字が
    /// 枠を避けるために、先に求める。カーソル横に出さないなら `None`。
    pub fn floating_box(&self, ctx: &egui::Context, canvas: egui::Rect) -> Option<egui::Rect> {
        let (_, computed, size) = self.floating_place(ctx, canvas);
        let held = self.dynamic.frozen.or(self.dynamic.previous);
        let at = held.filter(|_| self.composing).unwrap_or(computed);
        let rect = egui::Rect::from_min_size(egui::pos2(at.x, at.y), egui::vec2(size.w, size.h));
        self.dynamic.frame_enabled.then_some(rect)
    }

    /// カーソル横に入力欄を描く（動的入力がオンのときだけ）。
    ///
    /// - `canvas` … キャンバス（ビューポート）の矩形。この中に収める
    /// - `tool_active` … コマンドを実行中か（選択待ちを含む）
    /// - `dimension` … 寸法入力に参加中なら、基点から（固定をかけた後の）カーソルまでの
    ///   長さと角度（カーソルが無ければ `None` の中身）。参加していなければ `None`
    ///
    /// **何もしていないときも入力欄は毎フレーム描く。** egui は描かれなかった
    /// ウィジェットのフォーカスを外すので、描くのをやめるとキー入力が流れなくなる。
    /// そのときは不透明度 0 で描いて見た目だけ消す。
    /// `set_invisible` は使わない。`TextEdit` は「見えている」ときしか IME へ
    /// 入力欄の位置を伝えない（`PlatformOutput::ime`）ので、変換が始まらなくなる。
    pub fn show_floating(
        &mut self,
        ctx: &egui::Context,
        prompt: &str,
        canvas: egui::Rect,
        tool_active: bool,
        dimension: Option<Option<DimValues>>,
    ) {
        if !self.dynamic.frame_enabled {
            return;
        }
        // 寸法入力の欄を出すか。変換中は直前の見た目を保つ（入力欄を動かさない）。
        let fields = self.fields_visible(dimension.is_some());
        if !self.composing {
            self.dim.fields_shown = fields;
        }
        let live = dimension.flatten();

        let now = ctx.input(|i| i.time);
        let error_remaining = self.recent_error.as_mut().and_then(|e| {
            let shown_at = *e.shown_at.get_or_insert(now);
            dynamic::error_remaining(shown_at, now)
        });
        if let Some(remaining) = error_remaining {
            // 期限が来たら消えるように再描画を予約する。
            ctx.request_repaint_after(Duration::from_secs_f64(remaining));
        }
        let visible = dynamic::is_visible(Activity {
            tool_active,
            has_input: !self.input.is_empty(),
            composing: self.composing,
            error_shown: error_remaining.is_some(),
        });

        let area_id = egui::Id::new(DYN_AREA_ID);
        let (anchor, computed, _) = self.floating_place(ctx, canvas);
        let pos = dynamic::resolve_position(
            self.composing,
            &mut self.dynamic.frozen,
            self.dynamic.previous,
            computed,
        );
        self.dynamic.previous = Some(pos);

        let area = egui::Area::new(area_id)
            .order(egui::Order::Foreground)
            .fixed_pos(egui::pos2(pos.x, pos.y))
            .constrain_to(canvas)
            // クリックを素通しする。キャンバスの点の指定やホバーを奪わないように。
            // キー入力はフォーカスで届くので、ここを切っても入力欄は動く。
            .interactable(false)
            .fade_in(false)
            .show(ctx, |ui| {
                // **入力欄より前（上・左）に来るものは、見せるときも隠すときも同じ並びで描く。**
                // 並びが変わると変換が始まったフレームで入力欄が動き、入力欄に付いて出る
                // IME の候補ウィンドウが最初の 1 打鍵で跳ねる（Area は固定していても）。
                // 隠すときは同じ並びのまま不透明度 0 にする。
                // モーダルが出ている間も隠す。描くのはやめない（IME とフォーカスの制約）。
                if !visible || self.modal_open {
                    ui.multiply_opacity(0.0);
                }
                // Area の中身の最大幅は前フレームの大きさになっているので、
                // 広げないと長いプロンプトが前フレームの幅で折り返される。
                ui.set_max_width(DYN_MAX_WIDTH.min(canvas.width()));
                floating_frame(ui).show(ui, |ui| {
                    let shown = prompt::fold(prompt, ui.available_width(), |text| {
                        let (text, font) =
                            (text.to_owned(), egui::TextStyle::Body.resolve(ui.style()));
                        let galley = ui
                            .painter()
                            .layout_no_wrap(text, font, egui::Color32::WHITE);
                        galley.size().x
                    });
                    ui.label(egui::RichText::new(shown).color(ui.visuals().strong_text_color()));
                    ui.horizontal(|ui| {
                        if fields {
                            self.show_dimension_fields(ui, live);
                        } else {
                            self.show_input(ui, DYN_INPUT_WIDTH, None);
                        }
                        // `[変換中]` は入力欄の後ろに置く。前に置くと入力欄が右へずれる。
                        // 変換していないときも幅は確保して見えなくするだけにする。
                        // 変換が始まって Area が広がると、キャンバスの右端寄りでは
                        // `constrain_to` が次のフレームで Area を左へ押し戻し、
                        // 入力欄（と候補ウィンドウ）が跳ねる。
                        ui.add_visible(
                            self.composing,
                            egui::Label::new(
                                egui::RichText::new(COMPOSING_BADGE)
                                    .monospace()
                                    .color(COMPOSING_COLOR),
                            ),
                        );
                    });
                    // **ここに、出たり消えたりするものを足さない**（候補・エラー・ヒントなど）。
                    // 入力欄より後ろ（下）でも、Area の大きさが変われば次のフレームで置き直され、
                    // 作図領域の下端・右端寄りで入力欄が跳ねる（Issue #93）。
                });
            });
        #[cfg(test)]
        {
            self.floating_rect = Some(area.response.rect);
        }

        // 候補・エラーとヒントは、入力欄の枠を描き終えてから、その矩形の外側に別の `Area` で出す。
        // 入力欄の枠の位置・大きさには一切影響しない（ADR-0048・ADR-0053）。
        let floating = FloatingBox {
            rect: area.response.rect,
            visible,
            cursor: anchor,
            canvas,
        };
        let attached = self.show_attached(ctx, &floating, error_remaining.is_some());
        self.show_hint(ctx, prompt, &floating, attached, fields);
    }

    /// 入力欄の枠に付属する表示（コマンド候補とエラーの行）を、枠のそばに出す（Issue #93、ADR-0053）。
    /// 出したものの矩形を返す。
    ///
    /// **入力欄とは別の `Area`** に出すので、候補が増減しても、エラーが出て消えても、入力欄は動かない。
    /// 置き場所は [`dynamic::place_attached`]。`Enter` で何が実行されるかを見せるものなので、
    /// ヒントと違って必ずどこかに出す。
    ///
    /// **変換中は候補を出さない。** 入力欄のすぐ下に出る変換候補のウィンドウと重なるうえ、
    /// 変換中は候補の操作も止まっている（ADR-0002）。エラーは残す（読み終わる前に消えないように）。
    ///
    /// `error_shown` … 直近のエラーがまだ表示期間内か。
    fn show_attached(
        &mut self,
        ctx: &egui::Context,
        floating: &FloatingBox,
        error_shown: bool,
    ) -> Option<Bounds> {
        let suggestions = self.suggestions.is_visible() && !self.composing;
        let error = self.recent_error.as_ref().filter(|_| error_shown);
        let note = self.note.as_ref();
        // 変換中は、前に打った分の答えになる。
        let answer = self.answer.as_ref().filter(|_| !self.composing);
        let has_rows = suggestions || error.is_some() || note.is_some() || answer.is_some();
        if !floating.visible || self.modal_open || !has_rows {
            return None;
        }
        let shown = ATTACHED_AREA.show(
            ctx,
            floating,
            |size| {
                Some(dynamic::place_attached(
                    bounds_of(floating.rect),
                    floating.cursor,
                    size,
                    floating.bounds(),
                ))
            },
            |ui| {
                let frame = floating_frame(ui);
                let widest = floating.room() - frame.total_margin().sum().x;
                frame.show(ui, |ui| {
                    if suggestions {
                        ui.scope(|ui| {
                            // 1 行 1 件なので折り返さない。長い行のために、作図領域いっぱいまで広げる。
                            ui.set_max_width(widest);
                            self.suggestion_rows(ui);
                        });
                    }
                    if let Some(answer) = answer {
                        ui.monospace(format!("= {answer}"));
                    }
                    if let Some(note) = note {
                        ui.colored_label(NOTE_COLOR, egui::RichText::new(note).monospace());
                    }
                    if let Some(e) = error {
                        let color = match e.kind {
                            LineKind::Warning => ui.visuals().warn_fg_color,
                            _ => ERROR_COLOR,
                        };
                        ui.colored_label(color, egui::RichText::new(&e.text).monospace());
                    }
                });
            },
        )?;
        #[cfg(test)]
        {
            self.attached_shown = Some(ShownAttached {
                suggestions,
                error: error.is_some(),
                note: note.cloned(),
                answer: answer.cloned(),
                area: shown,
            });
        }
        Some(bounds_of(shown.rect))
    }

    /// このフレームで見せた付属の表示（テスト用）。出さなかったフレームは `None`。
    #[cfg(test)]
    pub fn attached_shown(&self) -> Option<&ShownAttached> {
        self.attached_shown.as_ref()
    }

    /// いま出すヒントの中身。出すものが無ければ `None`。
    ///
    /// - 候補が出ていれば、`Enter` で実行される候補（`⏎` の行）の説明（段階 1）
    /// - コマンドの実行中なら、今の段階でできること（段階 2）。プロンプト・`Session` の段階
    ///   （[`Self::set_hint_stage`]）・寸法入力の欄・作図補助の状態から組み立てる
    ///
    /// 実行中は候補を出さないので、2 つが同時に当てはまることは無い。
    fn current_hint(&self, prompt: &str, fields: bool) -> Option<Hint> {
        if let Some(index) = self.suggestions.effective_index(&self.input) {
            return hint::for_command(self.suggestions.items.get(index)?.name);
        }
        let (stage, assists) = self.hint.stage?;
        // 入力欄に文字があれば、Ctrl+Z は入力欄のもの（1 手戻らない。`consume_keys`）。
        let stage = actions::Stage {
            can_step_back: stage.can_step_back && self.input.is_empty(),
            // 座標は `Enter` でだけ決まる。
            click_confirms: stage.click_confirms && !coord::looks_like_point(&self.input),
            escape_clears: stage.escape_clears && self.given.is_empty(),
            escape_restores: stage.escape_clears && self.has_changed_given(),
            ..stage
        };
        let buffer = dimension::classify(&self.input);
        let dim = self.dim_hint(fields);
        // 寸法入力のキーを扱う段階での数値の打ちかけ（`-` だけ）。値にならないので「打った」に数えない。
        // 寸法入力に参加しない段階（名前を打つ段階など）の `-` は、名前の 1 文字目でありうるので
        // ふつうに打った文字として数える（Issue #106 の 1）。
        let incomplete_number = dim.is_some() && buffer == dimension::BufferKind::Incomplete;
        // 確定すれば送られる文字があるか。
        let typed = buffer != dimension::BufferKind::Empty && !incomplete_number;
        let mut built = actions::build(prompt, stage, dim, typed, assists);
        // 文字を続けて置いているときに、次のコマンドのつもりで打った `L` は、次の文字になる。
        let is_option = || {
            let mut keys = prompt::parse(prompt).options.into_iter().map(|o| o.key);
            keys.any(|key| key.eq_ignore_ascii_case(self.input.trim()))
        };
        if stage.words_become_text && !self.composing && !is_option() {
            if let Some(command) = tools::lookup(&self.input) {
                let name = command.name;
                built.tell_enter(format!(
                    "次の文字にする（{name} は、空の Enter で終えてから）"
                ));
            }
        }
        // 寸法入力の段階で数値を打ちかけているときの Enter は、空の Enter の意味（`<Enter で終了>` など）にも
        // ならず「不明なオプション」で断られる。Tab と同じく出さない（PR #104 の操作レビュー）。
        if incomplete_number {
            built
                .items
                .retain(|a| !matches!(a.key.as_str(), "Enter" | "クリック"));
        }
        (!built.items.is_empty()).then_some(Hint::Actions(built))
    }

    /// 寸法入力の `Tab` / `Enter` / `Esc` の効き目。寸法入力のキーを扱う段階（[`Self::dimension_active`]）
    /// でなければ `None`。
    ///
    /// **実際のキー処理（[`Self::consume_keys`] / [`Self::resolve_pending`]）が呼ぶのと同じ
    /// `DimState::tab_in` / `enter_values` / `escape` を、状態の写しで動かした結果**を詰める。
    /// ヒントのために判定を書き直すと、打ちかけ・座標・オプションの文字でずれる（PR #104 のレビュー）。
    fn dim_hint(&self, fields: bool) -> Option<actions::DimHint> {
        if !self.dimension_active() {
            return None;
        }
        let buffer = dimension::classify(&self.input);
        let state = self.dim.state;

        let mut after_tab = state;
        let tab = match after_tab.tab_in(self.dim.kind, buffer) {
            TabOutcome::Moved { consumed } => match (consumed, after_tab.field != state.field) {
                (true, true) => Some(actions::DimTab::LockAndMove {
                    locked: state.field,
                    to: after_tab.field,
                }),
                (true, false) => Some(actions::DimTab::Lock(state.field)),
                (false, true) => Some(actions::DimTab::Move(after_tab.field)),
                (false, false) => None,
            },
            TabOutcome::Ignored | TabOutcome::Rejected(_) => None,
        };

        let mut after_esc = state;
        let esc = after_esc.escape(buffer).then(|| actions::EscClears {
            locks: !state.locks.is_empty(),
            input: !matches!(buffer, dimension::BufferKind::Empty),
        });

        Some(actions::DimHint {
            kind: self.dim.kind,
            field: fields.then_some(state.field),
            tab,
            enter_confirms: state.enter_values(buffer).is_some(),
            esc,
        })
    }

    /// 入力欄のそばに出し続ける知らせを決める。描く前に毎フレーム呼ぶ。無ければ `None`。
    pub fn set_note(&mut self, note: Option<String>) {
        self.note = note;
    }

    /// 実行中のコマンドの段階と作図補助の状態を伝える（「今できること」の材料。Issue #27 段階 2）。
    /// 動的入力を描く前に毎フレーム呼ぶ。何も実行しておらず、囲みの途中でもなければ `None`。
    pub fn set_hint_stage(&mut self, stage: Option<(actions::Stage, actions::Assists)>) {
        self.hint.stage = stage;
    }

    /// このフレームで、カーソルのそばに描いた値（`回転角 45°`）の矩形を伝える。ヒントは、これを隠さない所に置く。
    /// 動的入力を描く前に毎フレーム呼ぶ。描かなければ `None`。
    pub fn set_cursor_label(&mut self, label: Option<egui::Rect>) {
        self.hint.label = label;
    }

    /// 動的入力の枠のそばにヒントを出す（Issue #27、ADR-0048）。
    ///
    /// `attached` … このフレームで描いた付属の表示（候補・エラー）の矩形。ヒントはその外側に置く。
    ///
    /// 入力欄とは別の `Area` に、測ってから置く（[`SideArea::show`]）。
    /// どこにも入らなければ出さない（[`hint::place_hint`]）。
    fn show_hint(
        &mut self,
        ctx: &egui::Context,
        prompt: &str,
        floating: &FloatingBox,
        attached: Option<Bounds>,
        fields: bool,
    ) {
        let situation = hint::Situation {
            enabled: self.hint.enabled,
            dynamic: self.dynamic.frame_enabled,
            box_visible: floating.visible,
            needs_guide: self.hint.stage.is_some(),
            composing: self.composing,
            modal_open: self.modal_open,
        };
        // 変換中は消すが、終わったら同じ所に出す。
        let last = self.hint.side;
        if !self.composing {
            self.hint.side = None;
        }
        if !hint::allowed(situation) {
            return;
        }
        let Some(content) = self.current_hint(prompt, fields) else {
            return;
        };

        let label = self.hint.label.map(bounds_of);
        let side = &mut self.hint.side;
        let _shown = HINT_AREA.show(
            ctx,
            floating,
            |size| {
                if !floating.visible {
                    // 枠が見えていないので、枠の代わりに出す。
                    let pos = dynamic::place(floating.cursor, size, floating.bounds());
                    return Some(pos);
                }
                let (at, pos) = hint::place_hint(
                    bounds_of(floating.rect),
                    attached,
                    label,
                    floating.cursor,
                    size,
                    floating.bounds(),
                    last,
                )?;
                *side = Some(at);
                Some(pos)
            },
            |ui| draw_hint(ui, &content),
        );
        #[cfg(test)]
        {
            self.hint.shown = _shown.map(|area| ShownHint {
                hint: content,
                area,
            });
        }
    }

    /// このフレームで見せたヒント（テスト用）。出さなかったフレーム・egui が見せずに描いた
    /// フレームは `None`。
    #[cfg(test)]
    pub fn hint_shown(&self) -> Option<&Hint> {
        self.hint
            .shown
            .as_ref()
            .filter(|s| s.area.visible)
            .map(|s| &s.hint)
    }

    /// このフレームで見せたヒントの矩形（テスト用）。
    #[cfg(test)]
    pub fn hint_rect(&self) -> Option<egui::Rect> {
        self.hint
            .shown
            .as_ref()
            .filter(|s| s.area.visible)
            .map(|s| s.area.rect)
    }

    /// このフレームで描いたヒントの `Area` の詳細（テスト用）。
    #[cfg(test)]
    pub fn hint_drawn(&self) -> Option<&ShownArea> {
        self.hint.shown.as_ref().map(|s| &s.area)
    }

    /// ヒントを測った `Area` の中が見えていたか（テスト用）。
    #[cfg(test)]
    pub fn hint_measure_visible(&self) -> Option<bool> {
        self.hint_drawn().map(|a| a.measure_visible)
    }

    /// このフレームで描いたカーソル横の枠の矩形（テスト用）。
    #[cfg(test)]
    pub fn floating_rect(&self) -> Option<egui::Rect> {
        self.floating_rect
    }

    /// 寸法入力の欄（「長さ」「角度」の 2 欄、円の四分点のグリップでは「半径」の 1 欄など）を描く。
    ///
    /// **`TextEdit` は 1 つだけ**。入力中の欄の位置に本物の入力欄を置き、もう片方は
    /// 値を描くだけにする。2 つ描くとフォーカスと IME の出力先が 2 つになる（ADR-0034 決定 6）。
    ///
    /// 錠前の幅は固定していなくても常に確保する。固定した瞬間に後ろの欄
    /// （入力欄のことがある）が右へずれないように。
    fn show_dimension_fields(&mut self, ui: &mut egui::Ui, live: Option<DimValues>) {
        let state = self.dim.state;
        let kind = self.dim.kind;
        for &field in kind.fields() {
            let locked = state.locks.get(field);
            let live_value = live.and_then(|l| l.get(field));
            let format = |v: f64| field.format(v);
            // 固定値を優先し、無ければライブ値。どちらも無ければ（カーソルが無い・
            // 基点と同じで向きが無い）横棒。
            let shown = locked.or(live_value).map_or_else(|| "-".to_owned(), format);
            let name = kind.name(field);
            let active = field == state.field;
            let name_color = if active {
                ui.visuals().strong_text_color()
            } else {
                ui.visuals().weak_text_color()
            };
            ui.label(egui::RichText::new(name).color(name_color));
            if active {
                self.show_input(ui, DIM_FIELD_WIDTH, Some(&shown));
            } else {
                show_value_field(ui, &shown, locked.is_some());
            }
            lock_icon(ui, locked.is_some());
        }
    }

    /// 入力欄に打ちかけの文字があるか。空白だけなら、打ちかけとは見なさない。
    #[must_use]
    pub fn has_input(&self) -> bool {
        !self.input.trim().is_empty()
    }

    /// 空白だけの入力を消す。変換中は触らない（ADR-0002）。
    pub fn drop_blank_input(&mut self) {
        if !self.composing && !self.has_input() {
            self.input.clear();
        }
    }

    /// `Enter` が押されたのと同じ確定を頼む（作図領域の右クリック。ADR-0052）。
    ///
    /// 確定そのものは [`Self::finish_frame`] が `Enter` とまったく同じに行う（打ちかけの文字・
    /// 寸法入力の欄・候補）。変換中は何もしない（ADR-0002）。
    pub fn press_enter(&mut self) {
        if !self.composing {
            self.pending.get_or_insert(Submission::Text(String::new()));
        }
    }

    /// 入力欄を描いたあとに呼び、このフレームの確定操作を返す。
    pub fn finish_frame(&mut self) -> Submission {
        let submission = self.resolve_pending();
        if submission != Submission::None {
            self.dismiss_error();
        }
        submission
    }

    fn resolve_pending(&mut self) -> Submission {
        self.entered_number = calc::number(&self.input).map(|_| self.input.clone());
        match self.pending.take() {
            Some(Submission::Cancel) => {
                self.clear_input();
                self.suggestions.clear();
                Submission::Cancel
            }
            Some(Submission::Text(_)) => {
                // 寸法入力の欄で確定した。固定値と入力中の値（無い欄はカーソルから）。
                // 何も無ければ（空 Enter）・数値以外なら、従来どおりの扱いに落とす。
                if self.dimension_active() {
                    let values = self
                        .dim
                        .state
                        .enter_values(dimension::classify(&self.input));
                    if let Some(values) = values {
                        self.tell_field_answer();
                        self.clear_input();
                        self.suggestions.clear();
                        return Submission::Dimension(values);
                    }
                }
                // 候補が出ていればそれを実行する。候補が無いときだけ入力文字列を使う。
                // 未選択でも先頭候補が実行されるので、`L` + Enter で LINE が起動する。
                let text = self
                    .suggestions
                    .effective_name(&self.input)
                    .unwrap_or_else(|| self.input.trim().to_owned());
                self.clear_input();
                self.suggestions.clear();
                if text.is_empty() {
                    Submission::Empty
                } else {
                    Submission::Text(text)
                }
            }
            _ => Submission::None,
        }
    }

    /// 入力に合わせて候補を作り直す。
    ///
    /// 変換中は入力欄に未確定文字列が入っているので触らない（ADR-0002）。
    fn refresh_suggestions(&mut self, allow: bool) {
        if self.composing {
            return;
        }
        if !allow {
            self.suggestions.clear();
            return;
        }
        self.suggestions.update(&self.input);
    }

    /// このフレームのキー入力を消費し、確定操作があれば返す。
    ///
    /// 候補の操作キー（`Tab` / `↑` / `↓`）は `TextEdit` を描く前に奪う。
    /// あとから処理すると `TextEdit` にカーソル移動として取られてしまう。
    fn consume_keys(&mut self, i: &mut egui::InputState) -> Option<Submission> {
        const NONE: egui::Modifiers = egui::Modifiers::NONE;

        if i.consume_key(NONE, egui::Key::Escape) {
            // 候補が出ていれば、まず候補だけを閉じる。
            // いきなりコマンドを中断すると、打ち間違いのやり直しが面倒になる。
            if self.suggestions.is_visible() {
                self.suggestions.dismiss(&self.input);
                return None;
            }
            // 寸法入力では、固定か入力があればまずそれを全部解除する。
            // 何も無ければ従来どおり中断する。
            if self.dimension_active() && self.dim.state.escape(dimension::classify(&self.input)) {
                self.clear_input();
                return None;
            }
            if self.escape_clears && self.has_changed_given() {
                self.put_back(self.given.clone());
                return None;
            }
            if self.escape_clears && self.given.is_empty() && self.has_input() {
                self.clear_input();
                return None;
            }
            self.drop_blank_input();
            return Some(Submission::Cancel);
        }

        if self.suggestions.is_visible() {
            if i.consume_key(NONE, egui::Key::ArrowDown) {
                self.suggestions.move_selection(1);
                return None;
            }
            if i.consume_key(NONE, egui::Key::ArrowUp) {
                self.suggestions.move_selection(-1);
                return None;
            }
            if i.consume_key(NONE, egui::Key::Tab) {
                // Enter で実行される候補をそのまま入力欄へ入れる。
                if let Some(name) = self.suggestions.completion(&self.input) {
                    self.input = name;
                    self.caret_to_end = true;
                    self.suggestions.update(&self.input);
                }
                return None;
            }
        }

        // 寸法入力の Tab。候補が出ているときの Tab は上で補完に使われるので、ここには来ない
        // （ツール実行中は候補を出さないので、実際には重ならない）。
        if self.dimension_active() && i.consume_key(NONE, egui::Key::Tab) {
            let mut next = self.dim.state;
            let outcome = next.tab_in(self.dim.kind, dimension::classify(&self.input));
            if outcome == (TabOutcome::Moved { consumed: true }) {
                self.tell_field_answer();
            }
            self.dim.state = next;
            match outcome {
                TabOutcome::Moved { consumed: true } => self.input.clear(),
                TabOutcome::Moved { consumed: false } | TabOutcome::Ignored => {}
                TabOutcome::Rejected(e) => match calc::answer(&self.input) {
                    Some(Err(why)) => self.error(why),
                    _ => self.error(e.message()),
                },
            }
            return None;
        }
        // 動的入力オフでは欄が無いので固定できない。Tab が何もしないと、AutoCAD の感覚で
        // `100` Tab `90` と打った人の入力が `10090` につながる。入力は変えずに案内する。
        if !self.dynamic.frame_enabled
            && self.dim.base.is_some()
            && i.consume_key(NONE, egui::Key::Tab)
        {
            self.info(TAB_NEEDS_DYNAMIC);
            return None;
        }

        // AutoCAD では Space も Enter と同じく確定として働く。
        let enter = i.consume_key(NONE, egui::Key::Enter) || i.consume_key(NONE, egui::Key::Space);
        enter.then(|| Submission::Text(String::new())) // 中身は呼び出し側で詰める
    }

    /// 候補一覧を画面下のコマンドラインに描く（動的入力がオフのとき）。
    ///
    /// 動的入力がオンのときは、同じ行をカーソル横に出す（[`Self::show_attached`]）。
    fn show_suggestions(&self, ui: &mut egui::Ui) {
        if !self.suggestions.is_visible() {
            return;
        }
        egui::Frame::group(ui.style())
            .inner_margin(egui::Margin::symmetric(6, 3))
            .show(ui, |ui| self.suggestion_rows(ui));
    }

    /// 候補の行と、下に添えるキーの説明を描く。
    ///
    /// **`Enter` で実行される行が必ず分かる**ようにするのが目的。
    /// 未選択でも先頭候補が実行されるので、そのことが見えていないと
    /// 打ち間違いで意図しないコマンドが走ったときに原因が分からない。
    ///
    /// 目印は行頭の `⏎` と背景の 2 つ。**背景色とは別の視覚チャンネル**を併用するので、
    /// テーマや配色に関わらず読み取れる。
    fn suggestion_rows(&self, ui: &mut egui::Ui) {
        let effective = self.suggestions.effective_index(&self.input);

        ui.spacing_mut().item_spacing.y = 1.0;
        for (index, spec) in self.suggestions.items.iter().enumerate() {
            let runs = effective == Some(index);
            let picked = self.suggestions.selected == Some(index);

            // 明示的に選んだ行は濃く、既定で選ばれている行は薄く敷く。
            // Frame の fill なので背景が文字の下に来る
            // （行を描いた後に rect_filled すると文字の上に乗ってしまう）。
            let fill = if picked {
                ui.visuals().selection.bg_fill
            } else if runs {
                ui.visuals().selection.bg_fill.gamma_multiply(0.35)
            } else {
                egui::Color32::TRANSPARENT
            };

            egui::Frame::new()
                .fill(fill)
                .corner_radius(2)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let name_color = if runs {
                            ui.visuals().strong_text_color()
                        } else {
                            ui.visuals().text_color()
                        };
                        let weak = ui.visuals().weak_text_color();

                        // Enter で走る行の目印。幅を固定して桁が揃うようにする。
                        ui.monospace(
                            egui::RichText::new(if runs { "⏎ " } else { "  " }).color(name_color),
                        );
                        ui.monospace(
                            egui::RichText::new(format!("{:<10}", spec.name)).color(name_color),
                        );
                        let alias = spec.alias_text();
                        ui.monospace(egui::RichText::new(format!("{alias:<10}")).color(weak));
                        // 作図領域に入りきらない説明は「…」で切る。
                        let summary = egui::RichText::new(spec.summary_with_key())
                            .monospace()
                            .color(weak);
                        ui.add(egui::Label::new(summary).truncate());
                    });
                });
        }
        let keys = match effective {
            Some(_) => "Enter で ⏎ の行を実行  ↑↓ 選択  Tab 補完",
            None => "Enter では実行しません  ↑↓ 選択  Tab 補完",
        };
        ui.monospace(
            egui::RichText::new(keys)
                .small()
                .color(ui.visuals().weak_text_color()),
        );
    }
}

/// 式を打ったときに履歴へ残す行（`長さ: 1200-45*2 = 1110`）。
#[must_use]
pub fn answer_line(name: Option<&str>, typed: &str, answer: &str) -> String {
    let typed = calc::normalize(typed);
    let sum = format!("{} = {answer}", typed.trim());
    name.map_or_else(|| sum.clone(), |name| format!("{name}: {sum}"))
}

/// 画面下のプロンプトの行の高さ [px]。入力欄があってもなくても同じにする。
fn input_row_height(ui: &egui::Ui) -> f32 {
    let edit = ui.text_style_height(&egui::TextStyle::Monospace) + INPUT_MARGIN.sum().y;
    edit.max(ui.spacing().interact_size.y).ceil()
}

/// egui の矩形を、配置の純粋関数が扱う領域に写す。
fn bounds_of(r: egui::Rect) -> Bounds {
    Bounds {
        left: r.left(),
        top: r.top(),
        right: r.right(),
        bottom: r.bottom(),
    }
}

/// このフレームで描いた、カーソル横の入力欄の枠。そばに出すもの（付属の表示・ヒント）を置く基準。
#[derive(Clone, Copy, Debug)]
struct FloatingBox {
    /// 枠（入力欄の `Area`）の矩形。
    rect: egui::Rect,
    /// 枠が見えているか（何もしていなければ見えない）。
    visible: bool,
    /// 枠の基準にしたカーソル位置。
    cursor: Point,
    /// 収める領域（作図領域）。
    canvas: egui::Rect,
}

impl FloatingBox {
    /// そばに出すものを収める領域。作図領域を、縁が整数になるよう内側へ 1px 未満縮めたもの。
    ///
    /// 作図領域の下端は、画面下の履歴の高さしだいで端数になる。`Area` の位置は整数の px に
    /// 丸められるので、端数の縁にそろえて置くと、丸めたぶん縁からはみ出す。
    fn bounds(&self) -> Bounds {
        Bounds {
            left: self.canvas.left().ceil(),
            top: self.canvas.top().ceil(),
            right: self.canvas.right().floor(),
            bottom: self.canvas.bottom().floor(),
        }
    }

    /// そばに出すものに使える幅 [px]（[`Self::bounds`] の幅）。
    fn room(&self) -> f32 {
        let b = self.bounds();
        b.right - b.left
    }
}

/// カーソル横の枠の見た目。入力欄の枠と付属の表示で同じにして、ひとまとまりに見せる。
fn floating_frame(ui: &egui::Ui) -> egui::Frame {
    let visuals = ui.visuals();
    egui::Frame::new()
        .fill(visuals.window_fill.gamma_multiply(DYN_BACKGROUND_OPACITY))
        .stroke(visuals.window_stroke)
        .corner_radius(4)
        .inner_margin(egui::Margin::same(6))
}

/// 入力欄の枠のそばに出す、入力欄とは別の `Area`（付属の表示とヒント）。
///
/// 別の `Area` にするのは、中身が増減しても入力欄の `Area` の大きさが変わらないようにするため。
/// 大きさが変わると、作図領域の端で置き直されて入力欄が跳ねる（ADR-0048・ADR-0053）。
struct SideArea {
    /// 見せる `Area` の ID。
    id: &'static str,
    /// 大きさを測るための、見えない `Area` の ID。
    measure_id: &'static str,
    /// 重なりの順。
    order: egui::Order,
    /// 中身の最大幅 [px]。長い行はここか、作図領域の幅で折り返す（狭い方）。
    max_width: f32,
}

/// [`SideArea`] を描いた結果。
#[derive(Clone, Copy, Debug)]
pub struct ShownArea {
    /// 描いた矩形（このフレームの中身の大きさ）。
    pub rect: egui::Rect,
    /// 置き場所を決めるのに使った大きさ。描いた矩形の大きさと一致しなければ、
    /// 大きさを知らずに置いている（枠やカーソルに重なりうる）。
    #[cfg_attr(not(test), allow(dead_code))]
    pub placed_size: Size,
    /// 中が実際に見えていたか。
    #[cfg_attr(not(test), allow(dead_code))]
    pub visible: bool,
    /// 測った `Area` の中が見えていたか（見えてはいけない）。
    #[cfg_attr(not(test), allow(dead_code))]
    pub measure_visible: bool,
}

impl SideArea {
    /// 中身を測り、`place` が決めた位置に、**同じフレームで**描く。`place` が `None` なら出さない。
    ///
    /// 大きさは、置く前に**このフレームの中身を見えない別の `Area` で描いて測る**（ADR-0048 決定 3）。
    /// 見せる `Area` の大きさは前フレームの実寸なので、中身が変わったフレームにそれを使うと、
    /// 古い大きさで置いて枠やカーソルに重なりうる。`Area::sizing_pass` は使わない（毎フレーム
    /// 再描画を予約してしまう）。中身は軽い（ラベル数行とアイコン）ので、2 回描いても負担にならない。
    ///
    /// `floating` … 入力欄の枠。収める領域（作図領域）もこれが持つ。はみ出したぶんはそこで切る。
    fn show(
        &self,
        ctx: &egui::Context,
        floating: &FloatingBox,
        place: impl FnOnce(Size) -> Option<Point>,
        contents: impl Fn(&mut egui::Ui),
    ) -> Option<ShownArea> {
        let origin = floating.canvas.left_top();
        let (measured, measure_visible) = self.draw(ctx, floating, origin, true, &contents);
        let placed_size = Size {
            w: measured.width(),
            h: measured.height(),
        };
        let pos = place(placed_size)?;
        let pos = egui::pos2(pos.x, pos.y);
        let (rect, visible) = self.draw(ctx, floating, pos, false, &contents);
        Some(ShownArea {
            rect,
            placed_size,
            visible,
            measure_visible,
        })
    }

    /// `Area` を 1 つ描き、その矩形と、中が見えていたかを返す。
    ///
    /// `measuring` … 大きさを測るだけ（中を見えなくする）。
    ///
    /// `interactable(false)` でクリックとホバーを下（作図領域）へ素通しする。位置は呼び出し側が
    /// 作図領域の内側で決めているので、egui に押し戻させない（`constrain(false)`。押し戻されると
    /// 枠に重なりうる）。
    fn draw(
        &self,
        ctx: &egui::Context,
        floating: &FloatingBox,
        pos: egui::Pos2,
        measuring: bool,
        contents: impl Fn(&mut egui::Ui),
    ) -> (egui::Rect, bool) {
        let id = egui::Id::new(if measuring { self.measure_id } else { self.id });
        let area = || {
            egui::Area::new(id)
                .order(self.order)
                .fixed_pos(pos)
                .constrain_to(floating.canvas)
                .constrain(false)
                .interactable(false)
                .fade_in(false)
        };
        // egui は、初めて出す `Area` を大きさを測るために 1 フレーム見せない。空で 1 回出して
        // それを済ませ、起動してから最初に出すときも、中身を最初のフレームから見せる。
        if egui::AreaState::load(ctx, id).is_none() {
            area().show(ctx, |_| {});
        }
        let mut visible = false;
        let rect = area()
            .show(ctx, |ui| {
                if measuring {
                    ui.set_invisible();
                    // 見えない写しを読み上げソフトに読ませない（同じ行が 2 つに見える）。
                    ui.ctx()
                        .accesskit_node_builder(ui.unique_id(), |node| node.set_hidden());
                }
                visible = ui.is_visible();
                // Area の中身の最大幅は前フレームの大きさになっているので広げる。
                // 測る Area と見せる Area で折り返しの幅が同じになるよう、どちらもここで決める。
                // 作図領域より広くはしない（右端がパネルの下に隠れて読めない）。
                ui.set_max_width(self.max_width.min(floating.room()));
                contents(ui);
                // 大きさの端数を切り上げて、縁にそろえて置いたときの位置も整数にする
                // （[`FloatingBox::bounds`] と同じ理由）。
                let used = ui.min_rect();
                ui.expand_to_include_rect(egui::Rect::from_min_size(used.min, used.size().ceil()));
            })
            .response
            .rect;
        (rect, visible)
    }
}

/// ヒントの中身を、枠ごと描く。
fn draw_hint(ui: &mut egui::Ui, content: &Hint) {
    let fill = ui
        .visuals()
        .window_fill
        .gamma_multiply(HINT_BACKGROUND_OPACITY);
    let stroke = ui.visuals().widgets.noninteractive.bg_stroke;
    egui::Frame::new()
        .fill(fill)
        .stroke(stroke)
        .corner_radius(4)
        .inner_margin(egui::Margin::same(5))
        .show(ui, |ui| match content {
            Hint::Command { name, description } => show_command_hint(ui, name, description),
            Hint::Actions(actions) => show_actions_hint(ui, actions),
        });
}

/// 「今できること」のヒント。キーを強く、意味を普通の色で、` · ` で区切って折り返す。
/// 2 行目に作図補助（F3 / F8 / F10）の状態を薄く出す（効く段階だけ）。
fn show_actions_hint(ui: &mut egui::Ui, actions: &actions::Actions) {
    ui.spacing_mut().item_spacing.y = 2.0;
    action_row(ui, &actions.items, false);
    if !actions.status.is_empty() {
        action_row(ui, &actions.status, true);
    }
    // 線を指すたびに出入りするので、ほかの字が動かないように最後に足す。
    if let Some(tip) = &actions.tip {
        action_row(ui, std::slice::from_ref(tip), false);
    }
}

/// 操作を 1 段落に並べる。`weak` なら全体を薄く小さく。
///
/// 1 つの操作（キー・意味・後ろの区切り）を 1 つのラベルにして、操作の途中で折り返さない。
/// 区切りは後ろに付けるので、行頭に `·` が来ない。
fn action_row(ui: &mut egui::Ui, items: &[actions::Action], weak: bool) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let size = if weak {
            HINT_TEXT_SIZE - 1.0
        } else {
            HINT_TEXT_SIZE
        };
        let (key_color, text_color) = if weak {
            (
                ui.visuals().weak_text_color(),
                ui.visuals().weak_text_color(),
            )
        } else {
            (ui.visuals().strong_text_color(), ui.visuals().text_color())
        };
        let sep_color = ui.visuals().weak_text_color();
        let font = egui::FontId::proportional(size);
        let format = |color| egui::TextFormat {
            font_id: font.clone(),
            color,
            ..Default::default()
        };
        for (i, item) in items.iter().enumerate() {
            let mut job = egui::text::LayoutJob::default();
            if !item.key.is_empty() {
                job.append(&item.key, 0.0, format(key_color));
            }
            if !item.text.is_empty() {
                let gap = if item.key.is_empty() { 0.0 } else { size / 3.0 };
                job.append(&item.text, gap, format(text_color));
            }
            if i + 1 < items.len() {
                job.append("·", size / 2.0, format(sep_color));
                job.append(" ", size / 2.0, format(sep_color));
            }
            ui.add(egui::Label::new(job).wrap_mode(egui::TextWrapMode::Extend));
        }
    });
}

/// コマンドの説明のヒント。左にリボンと同じアイコン、右に名前と説明。
fn show_command_hint(ui: &mut egui::Ui, name: &str, description: &str) {
    ui.horizontal_top(|ui| {
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(HINT_ICON_SIZE, HINT_ICON_SIZE),
            egui::Sense::hover(),
        );
        // アイコンの無いコマンド（QUIT）は空けたままにする。
        crate::ribbon::icons::paint(ui, name, rect, ui.visuals().text_color());
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.label(
                egui::RichText::new(name)
                    .monospace()
                    .color(ui.visuals().strong_text_color()),
            );
            for line in description.lines() {
                ui.label(
                    egui::RichText::new(line)
                        .size(HINT_TEXT_SIZE)
                        .color(ui.visuals().text_color()),
                );
            }
        });
    });
}

/// 寸法入力の、入力中でない欄。値を描くだけ（`TextEdit` にしない）。
///
/// 固定した値ははっきり（枠も錠前の色）、ライブ値は薄く描く。
fn show_value_field(ui: &mut egui::Ui, text: &str, locked: bool) {
    let (color, stroke) = if locked {
        (
            ui.visuals().strong_text_color(),
            egui::Stroke::new(1.0, LOCK_COLOR),
        )
    } else {
        (
            ui.visuals().weak_text_color(),
            ui.visuals().widgets.noninteractive.bg_stroke,
        )
    };
    egui::Frame::new()
        .fill(ui.visuals().extreme_bg_color)
        .stroke(stroke)
        .corner_radius(2)
        .inner_margin(egui::Margin::symmetric(4, 2))
        .show(ui, |ui| {
            ui.set_width(DIM_FIELD_WIDTH);
            ui.label(egui::RichText::new(text).monospace().color(color));
        });
}

/// 固定した欄の目印として、塗りの錠前を描く。
///
/// 絵文字の 🔒 は同梱フォントだと小さな丸にしか見えず、数字の 0 と紛らわしかった。
/// ユーザーが SVG の案から選んだ形（案 B: つる + 塗りの本体 + 抜いた鍵穴）を、
/// 16 単位の格子のまま描画命令で再現する。
///
/// 固定していないときも同じ大きさを確保する。目印の有無で欄の並びが変わると、
/// 入力欄が横にずれて日本語の変換候補が跳ねるため（ADR-0034）。
fn lock_icon(ui: &mut egui::Ui, visible: bool) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(LOCK_SIZE, LOCK_SIZE), egui::Sense::hover());
    if !visible || !ui.is_rect_visible(rect) {
        return;
    }
    let unit = LOCK_SIZE / 16.0;
    let at = |x: f32, y: f32| rect.min + egui::vec2(x * unit, y * unit);
    let painter = ui.painter();

    // つる: (5, 7.5) から上へ、中心 (8, 5)・半径 3 の上半円を回って (11, 7.5) へ下りる。
    let steps = 12_usize;
    let step = std::f32::consts::PI / 12.0;
    let mut shackle = vec![at(5.0, 7.5)];
    shackle.extend(
        std::iter::successors(Some(std::f32::consts::PI), |a| Some(a - step))
            .take(steps + 1)
            .map(|a| at(8.0 + 3.0 * a.cos(), 5.0 - 3.0 * a.sin())),
    );
    shackle.push(at(11.0, 7.5));
    painter.add(egui::Shape::line(
        shackle,
        egui::Stroke::new(1.8 * unit, LOCK_COLOR),
    ));

    // 本体と、背景色で抜いた鍵穴。
    let body = egui::Rect::from_min_max(at(2.5, 7.0), at(13.5, 15.0));
    painter.rect_filled(body, 1.6 * unit, LOCK_COLOR);
    let hole = ui.visuals().window_fill();
    painter.circle_filled(at(8.0, 10.3), 1.1 * unit, hole);
    painter.line_segment(
        [at(8.0, 10.8), at(8.0, 12.8)],
        egui::Stroke::new(1.3 * unit, hole),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_is_capped() {
        let mut c = CommandLine::new();
        for i in 0..(HISTORY_LIMIT + 50) {
            c.info(format!("line {i}"));
        }
        assert_eq!(c.history().count(), HISTORY_LIMIT);
        // 古い方から捨てられること。
        assert_eq!(c.history().next().unwrap().text, "line 50");
    }

    /// 欄の見せ方だけが変わっても（円の四分点から同じ点の別のグリップへなど）、固定は残さない。半径のつもりの値が
    /// 長さになる。
    #[test]
    fn changing_how_the_fields_look_drops_the_lock() {
        let mut c = CommandLine::new();
        c.dynamic.frame_enabled = true;
        let base = Some(Point2::new(1.0, 2.0));
        let lock = |c: &mut CommandLine| {
            c.set_dimension_base(base, DimKind::Radius);
            let number = dimension::BufferKind::Number(55.0);
            c.dim.state.tab_in(DimKind::Radius, number);
        };
        lock(&mut c);
        c.set_dimension_base(base, DimKind::Radius);
        assert!(c.dimension_locks().is_some(), "同じなら残る");
        c.set_dimension_base(base, DimKind::LengthAngle);
        assert_eq!(c.dimension_locks(), None);
        lock(&mut c);
        c.set_dimension_base(Some(Point2::ORIGIN), DimKind::Radius);
        assert_eq!(c.dimension_locks(), None, "基点が変わったとき");
    }

    #[test]
    fn remembers_last_command() {
        let mut c = CommandLine::new();
        assert!(c.last_command().is_none());
        c.remember_command("LINE");
        assert_eq!(c.last_command(), Some("LINE"));
        c.remember_command("CIRCLE");
        assert_eq!(c.last_command(), Some("CIRCLE"));
    }

    #[test]
    fn line_kinds_are_recorded() {
        let mut c = CommandLine::new();
        c.info("案内");
        c.warn("注意");
        c.error("失敗");
        let kinds: Vec<_> = c.history().map(|l| l.kind).collect();
        assert_eq!(
            kinds,
            vec![LineKind::Info, LineKind::Warning, LineKind::Error]
        );
    }

    /// 候補を作った状態を用意する。
    fn suggestions_for(input: &str) -> Suggestions {
        let mut s = Suggestions::default();
        s.update(input);
        s
    }

    fn effective(input: &str) -> Option<&'static str> {
        let s = suggestions_for(input);
        s.effective_index(input).map(|i| s.items[i].name)
    }

    /// **Issue #5 の本体。** 未選択でも先頭候補が実行対象になること。
    #[test]
    fn unselected_enter_runs_the_top_suggestion() {
        assert_eq!(effective("L"), Some("LINE"));
        assert_eq!(effective("REC"), Some("RECTANGLE"));
    }

    /// 次の 1 点の決め方の言葉（`END`）で、その場で効くコマンド（ENDCOMP）は走らない（Issue #117）。
    /// 自分で選べば走り、`Tab` の補完も効く。聞き返すコマンドは、今までどおり始まる。
    #[test]
    fn a_word_for_the_next_point_never_runs_an_instant_command() {
        for choice in AimChoice::GROUPS.into_iter().flatten() {
            let s = suggestions_for(choice.word());
            let index = s.effective_index(choice.word());
            let runs = index.map(|i| &s.items[i]);
            assert!(
                !runs.is_some_and(|c| matches!(c.kind, CommandKind::Immediate(_))),
                "{}: {runs:?}",
                choice.word()
            );
        }
        let mut s = suggestions_for("end");
        assert!(s.is_visible(), "候補には出る");
        assert_eq!(s.effective_name("end"), None);
        assert_eq!(s.completion("end").as_deref(), Some("ENDCOMP"));
        s.move_selection(1);
        assert_eq!(s.effective_name("end").as_deref(), Some("ENDCOMP"));
        assert_eq!(effective("ENDC"), Some("ENDCOMP"));
        assert_eq!(effective("INS"), Some("INSERT"));
    }

    /// 完全一致は先頭候補より優先されること。
    ///
    /// `SAVE` は `SAVEAS` の接頭辞でもあるので、並び順に関わらず SAVE が走ってほしい。
    #[test]
    fn exact_match_wins_over_the_first_row() {
        let s = suggestions_for("SAVE");
        assert!(
            s.items.len() >= 2,
            "前提: SAVE と SAVEAS が候補に出る（実際: {:?}）",
            s.items.iter().map(|c| c.name).collect::<Vec<_>>()
        );
        assert_eq!(effective("SAVE"), Some("SAVE"));
    }

    /// 完全一致の優先が候補の並び順に依存していないこと。
    ///
    /// 先頭以外の位置に完全一致があっても、そちらが選ばれる。
    #[test]
    fn exact_match_is_found_regardless_of_position() {
        let mut s = suggestions_for("S");
        assert!(s.items.len() >= 2, "前提: 候補が複数ある");

        // 完全一致（エイリアス "S" を持つ STRETCH）をわざと末尾へ動かす。
        let pos = s
            .items
            .iter()
            .position(|c| c.aliases.contains(&"S"))
            .expect("S を持つコマンドがあるはず");
        let spec = s.items.remove(pos);
        let name = spec.name;
        s.items.push(spec);

        let index = s.effective_index("S").unwrap();
        assert_eq!(s.items[index].name, name, "並び順に関わらず完全一致が勝つ");
        assert_eq!(index, s.items.len() - 1, "末尾に置いたものが選ばれている");
    }

    /// 明示的な選択がすべてに優先すること。
    #[test]
    fn explicit_selection_wins_over_exact_match() {
        let mut s = suggestions_for("SAVE");
        assert!(s.items.len() >= 2, "前提: 候補が複数ある");
        s.selected = Some(1);
        assert_eq!(s.effective_index("SAVE"), Some(1));
    }

    #[test]
    fn no_suggestions_means_no_effective_row() {
        let s = suggestions_for("XYZZY");
        assert!(!s.is_visible());
        assert_eq!(s.effective_index("XYZZY"), None);
        assert_eq!(s.effective_name("XYZZY"), None);
    }

    /// 上下キーで選択が動き、端では未選択へ戻ること。
    #[test]
    fn move_selection_falls_off_at_the_ends() {
        let mut s = suggestions_for("S");
        let last = s.items.len() - 1;

        s.move_selection(1);
        assert_eq!(s.selected, Some(0));
        s.move_selection(-1);
        assert_eq!(s.selected, None, "先頭から上へ抜けると未選択");

        s.move_selection(-1);
        assert_eq!(s.selected, Some(last), "未選択から上へ行くと末尾");
        s.move_selection(1);
        assert_eq!(s.selected, None, "末尾から下へ抜けると未選択");
    }

    /// 候補の顔ぶれが変わったら選択を解除すること。
    /// 位置だけ残ると別のコマンドを選んだつもりになる。
    #[test]
    fn changing_the_input_clears_the_selection() {
        let mut s = suggestions_for("S");
        s.selected = Some(1);
        s.update("L");
        assert_eq!(s.selected, None);
    }

    /// フォーカスが入力欄か無いときだけキーを扱い、パネルの入力欄が
    /// フォーカスを持っている（持っていた）間は扱わないこと。
    #[test]
    fn keys_belong_to_the_command_line_only_when_no_one_else_has_focus() {
        let input = egui::Id::new(INPUT_ID);
        let panel = egui::Id::new("panel");
        assert!(owns_keys(input, None, None), "起動直後");
        assert!(owns_keys(input, Some(input), Some(input)), "入力欄にある");
        assert!(owns_keys(input, Some(input), None), "入力欄から外れた直後");
        assert!(!owns_keys(input, None, Some(panel)), "パネルに移った");
        assert!(
            !owns_keys(input, Some(panel), Some(panel)),
            "パネルを編集中"
        );
        assert!(
            !owns_keys(input, Some(panel), None),
            "パネルで Esc（egui がフレームの最初にフォーカスを外す）"
        );
    }

    /// `Esc` で閉じた候補は、入力が同じ間は作り直しても出ないこと。
    /// 入力が変われば再び出ること。
    #[test]
    fn dismissed_suggestions_stay_closed_until_the_input_changes() {
        let mut s = suggestions_for("L");
        assert!(s.is_visible(), "前提");
        s.dismiss("L");
        s.update("L");
        assert!(!s.is_visible(), "同じ入力では出ない");
        s.update("LA");
        assert!(s.is_visible(), "入力が変われば出る");
        s.update("L");
        assert!(s.is_visible(), "一度変わったら閉じた記憶は消える");

        // 確定・中断・コマンド実行中の clear でも記憶は消える。
        s.dismiss("L");
        s.clear();
        s.update("L");
        assert!(s.is_visible(), "clear の後は同じ入力でも出る");
    }

    /// Tab の補完先は Enter で実行される候補と一致すること。
    /// 補完した結果と実行される内容が食い違うと混乱する。
    #[test]
    fn tab_completion_matches_what_enter_runs() {
        for input in ["L", "REC", "SAVE", "C"] {
            let s = suggestions_for(input);
            assert_eq!(
                s.completion(input),
                s.effective_name(input),
                "入力 {input:?}"
            );
        }
    }
}
