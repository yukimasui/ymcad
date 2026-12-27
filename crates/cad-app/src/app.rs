//! アプリケーション本体。

mod clipboard;

use std::time::{Duration, Instant};

use cad_core::geom::{Aabb, Point2};
use cad_core::snap::SnapKind;
use cad_core::Document;

use crate::autosave::{Autosave, Launch, Recovery};
use crate::cmdline::keys::DrawingKey;
use crate::cmdline::Submission;
use crate::component_panel::{ComponentPanel, PanelRequest};
use crate::context_menu::{self, ContextMenu};
use crate::drafting::{self, Drafting};
use crate::editing::EXIT_COMMAND;
use crate::enclosed::Tinted;
use crate::file_ops::{self, FileAction, FileOps, FileOutcome, PendingAction};
use crate::grid::{self, Grid};
use crate::grips::{edge_mark, shown, Grip};
use crate::hatch_bar::HatchBar;
use crate::help_window::{Chosen, HelpWindow};
use crate::hover::Hover;
use crate::input::{self, ViewAction};
use crate::layer_panel::{LayerPanel, PanelNotice};
use crate::layer_status;
use crate::notice::Notice;
use crate::print::Purpose;
use crate::properties::fmt_num;
use crate::properties_panel::{PanelInput, PropertiesPanel};
use crate::recent::RecentFiles;
use crate::render;
use crate::resolved::ResolvedInstances;
use crate::ribbon::{Press, Ribbon};
use crate::selection::WindowMode;
use crate::session::layers::hidden_count;
use crate::session::{ClickTarget, Session, UiAction};
use crate::settings::{Settings, SettingsStore, MIN_WINDOW};
use crate::shortcuts;
use crate::side_column::{Part, SideColumn};
use crate::snap::{SnapState, SnapStatus, RELEASE_RADIUS_PX};
use crate::snap_list;
use crate::status_toggle;
use crate::storage::Places;
use crate::text_editor::TextEditor;
use crate::tools::text::TextEntry;
use crate::tools::view::PrintAreaTool;
use crate::trace::Trace;
use crate::view_history::{View, ViewHistory};
use crate::viewport::Viewport;

mod side_panels;
mod two_clicks;

/// ZOOM ALL で使う既定の図面範囲（A3 横 420 × 297 mm）。
///
/// AutoCAD の ZOOM ALL は図面限界と図形範囲の広い方に合わせる。
/// 図面限界は本来 DXF の `$LIMMIN` / `$LIMMAX` に対応するドキュメントの属性なので、
/// Phase 6 で `Document` へ移して DXF と入出力する。それまでは定数で代用する。
fn default_drawing_limits() -> Aabb {
    Aabb::new(Point2::ORIGIN, Point2::new(420.0, 297.0))
}

/// ZOOM 時に取る余白の割合。
const FIT_MARGIN: f64 = 0.05;
/// クリック選択の拾い半径 [px]。画面上で一定になるようモデル空間へ換算して使う。
pub(crate) const PICK_RADIUS_PX: f32 = 6.0;
/// 押した位置から縦か横にこの距離 [px] を超えて動いたら、クリックではなく矩形選択とみなす。
///
/// 押している間に手が滑っただけのクリックを、小さな矩形にしないため。egui がドラッグとみなす 6px より
/// 広くないと、その滑りを救えない。
pub(crate) const DRAG_THRESHOLD_PX: f32 = 10.0;
/// 2 回のクリックの囲みの途中で、押してからこの距離 [px] を超えて動いたら、始めてあった囲みをやめて
/// ドラッグの囲みにする。
///
/// 角を押すときの手の滑りで、始めた囲みを失わないように、[`DRAG_THRESHOLD_PX`] より広い。
const NEW_WINDOW_PX: f32 = 24.0;
/// 動的入力がオフで効いていない間の、ステータスバーの `HINT` の ON の色の濃さ（Issue #27）。
const HINT_DORMANT_OPACITY: f32 = 0.45;

/// 前の表示がもう無いときの案内。
const NO_PREVIOUS_VIEW: &str = "これより前の表示はありません";
/// 全体表示の後、作図領域の大きさの変化に追わせる時間 [秒]。
const FIT_SETTLE_SECONDS: f64 = 1.0;
/// 履歴を広げても、作図領域・プロンプト・ステータスバーに残す高さ [px]。
const HISTORY_LEAVES: f32 = 240.0;
/// 最大化を頼んでから、効くのを待つ時間の上限 [秒]（対応しないウィンドウマネージャがある）。
const MAXIMIZE_WAIT_SECONDS: f64 = 3.0;

/// 何を画面に収めるか。
#[derive(Clone, Copy, Debug, PartialEq)]
enum FitTo {
    /// 図形。1 つも無ければ視点を変えない（図面を開いたとき）。
    Shapes,
    /// 図形。1 つも無ければ既定の図面範囲（ZOOM EXTENTS）。
    Extents,
    /// 図面範囲と図形（ZOOM ALL・起動したとき）。
    All,
}

/// 全体表示の最中。
///
/// 作図領域の大きさが変わっても図は動かない（ADR-0059）ので、全体表示の直後に大きさが変わると、
/// 収めたはずの図がずれたままになる。落ち着くまで合わせ直す。
#[derive(Clone, Copy, Debug)]
struct Fitting {
    to: FitTo,
    /// 最後に合わせたときの作図領域の大きさ。
    size: Option<egui::Vec2>,
    /// 時間を数え始めた時刻 [秒]。
    since: Option<f64>,
}

impl Fitting {
    fn new(to: FitTo) -> Self {
        Self {
            to,
            size: None,
            since: None,
        }
    }
}

/// 起動時の最大化の要求。
///
/// eframe はウィンドウを隠して作るので、作る時点の最大化の指定は X11 では捨てられる。
/// 最初のフレームを描いた後に、もう一度頼む。
#[derive(Clone, Copy, Debug, PartialEq)]
enum Maximize {
    /// 最初のフレームがまだ。
    FirstFrame,
    /// 次のフレームで頼む。
    Request,
    /// 頼んだ。効くのを待っている。
    Waiting { since: f64 },
    /// 済んだ（または頼んでいない）。
    Done,
}

/// ファイルを掴んでいる間の案内。
const DROP_HINT: &str = "ここに落とすと開きます";
const DROP_REFUSED_HINT: &str = ".ymc か .dxf を落としてください";

/// `1` にして起動すると、ステータスバーに描画時間を出す環境変数。
const FRAME_STATS: &str = "YMCAD_FRAME_STATS";
/// 三角形が多すぎて間引いたことの知らせ（[`render::TriangleLimit`]）。
const THINNED: &str =
    "注意: 図形が多すぎて描ききれないので、線を間引いて表示しています。図面は変わっていません";

/// 直近の描画時間を保持して平均と最大を出す。
///
/// 「10,000 要素で 60fps」という性能目標に対する実測値を画面に出すために使う。
/// egui は必要なときだけ再描画するので、フレーム間隔ではなく
/// **こちらが描画に費やした時間**を測る。60fps の予算は 16.6ms。
#[derive(Debug)]
struct DrawTimer {
    samples: [Duration; Self::WINDOW],
    next: usize,
    filled: usize,
}

impl DrawTimer {
    const WINDOW: usize = 60;

    fn new() -> Self {
        Self {
            samples: [Duration::ZERO; Self::WINDOW],
            next: 0,
            filled: 0,
        }
    }

    fn push(&mut self, d: Duration) {
        self.samples[self.next] = d;
        self.next = (self.next + 1) % Self::WINDOW;
        self.filled = (self.filled + 1).min(Self::WINDOW);
    }

    /// (平均, 最大) をミリ秒で返す。
    fn stats_ms(&self) -> (f64, f64) {
        if self.filled == 0 {
            return (0.0, 0.0);
        }
        let used = &self.samples[..self.filled];
        let sum: Duration = used.iter().sum();
        let max = used.iter().max().copied().unwrap_or_default();
        let avg = sum.as_secs_f64() * 1000.0 / f64::from(u32::try_from(self.filled).unwrap_or(1));
        (avg, max.as_secs_f64() * 1000.0)
    }
}

/// 選択の段階で、作図領域を主ボタンで押している間の状態。
#[derive(Clone, Copy, Debug)]
struct RectDrag {
    /// ボタンを押した位置（スクリーン座標）。
    from: egui::Pos2,
    /// 押したときに Shift が押されていたか（選択解除モード）。
    shift: bool,
}

impl RectDrag {
    /// `to` で離したら選択に使う矩形。押した位置から `threshold` までしか動いていなければ `None`（クリック）。
    fn window(self, to: egui::Pos2, threshold: f32) -> Option<(egui::Rect, WindowMode)> {
        let (rect, mode) = window_between(self.from, to);
        (rect.width() > threshold || rect.height() > threshold).then_some((rect, mode))
    }
}

/// `from` から `to` までの選択の矩形と、囲み方。
fn window_between(from: egui::Pos2, to: egui::Pos2) -> (egui::Rect, WindowMode) {
    let mode = WindowMode::from_drag(f64::from(from.x), f64::from(to.x));
    (egui::Rect::from_two_pos(from, to), mode)
}

/// 起動をまたいで残すもの（設定・最近使ったファイル・自動保存）。
#[derive(Debug)]
pub struct Storage {
    settings_store: SettingsStore,
    settings: Settings,
    /// 読めなかったときの案内。
    notes: Vec<String>,
    recent: RecentFiles,
    autosave: Autosave,
    /// 保存せずに終わった図面があれば、開き直す窓。
    recovery: Option<Recovery>,
}

impl Storage {
    /// `places` から読む。
    #[must_use]
    pub fn open(places: Places) -> Self {
        Self::open_as(places, Launch::current())
    }

    /// `launch` の ymcad として読む（テストで、強制終了した ymcad を作るため）。
    pub fn open_as(places: Places, launch: std::io::Result<Launch>) -> Self {
        let (settings_store, settings, note) = SettingsStore::load(places.settings);
        let (autosave, recovery, autosave_note) = Autosave::open(places.autosave, launch);
        Self {
            settings_store,
            settings,
            notes: note.into_iter().chain(autosave_note).collect(),
            recent: RecentFiles::load(places.recent),
            autosave,
            recovery,
        }
    }

    /// 読んだ設定（ウィンドウを作るのに使う）。
    #[must_use]
    pub fn settings(&self) -> Settings {
        self.settings.clone()
    }
}

/// 覚えるウィンドウの状態。
#[derive(Clone, Copy, Debug, Default)]
struct WindowState {
    size: egui::Vec2,
    maximized: bool,
}

/// ymcad のアプリケーション状態。
pub struct CadApp {
    /// 図面。変更は必ず `Document::apply` / `undo` / `redo` 経由で行う。
    doc: Document,
    /// モデル空間とスクリーン空間の対応。
    viewport: Viewport,
    /// 前の表示（ZOOM の `P`）の控え。
    views: ViewHistory,
    /// コマンドライン・ツール・選択。
    session: Session,
    /// オブジェクトスナップ。
    snap: SnapState,
    /// 直交モード（F8）と極トラッキング（F10）。UI の状態なので保存しない（ADR-0038）。
    drafting: Drafting,
    /// グリッドの表示と、グリッドへの吸い付き（Issue #134）。
    grid: Grid,
    /// このフレームで Shift による直交の一時反転を受け付けるか（Issue #36、ADR-0049）。
    ///
    /// フレームの頭（[`Self::shift_flip_for_frame`]）で 1 回だけ決める。実際に反転するのは、
    /// これに加えて基準点のある点の指定中（[`Self::shift_flip_active`]）だけ。
    /// 設定（`drafting`）は書き換えない。
    shift_flip: bool,
    /// コンポーネントインスタンスの展開結果。
    ///
    /// 派生データなので `Document` ではなくここに持ち、
    /// `Document::revision()` をキーに再構築する（ADR-0011）。
    resolved: ResolvedInstances,
    /// レイヤパネル。
    layer_panel: LayerPanel,
    /// コンポーネントのパネル。
    component_panel: ComponentPanel,
    /// プロパティパネル（選んだ図形の値とレイヤ）。
    properties_panel: PropertiesPanel,
    /// 右に積むパネルの幅と高さ。
    side: SideColumn,
    /// リボン（画面上端のタブつきアイコンバー）。
    ribbon: Ribbon,
    /// ファイル操作と未保存確認。
    files: FileOps,
    /// 最近使ったファイル。
    recent: RecentFiles,
    /// 設定ファイル。
    settings_store: SettingsStore,
    /// 保存していない変更の自動保存（Issue #124、ADR-0063）。
    autosave: Autosave,
    /// ウィンドウが隠れた時刻。表に出ている間は `None`。
    hidden_since: Option<Instant>,
    /// 覚えるウィンドウの大きさと最大化。
    window: WindowState,
    /// ウィンドウに出しているタイトル。
    title: String,
    /// 終了してよいと判断した状態。
    quitting: bool,
    /// このフレームで吸着したスナップ候補。
    snapped: Option<cad_core::snap::SnapCandidate>,
    /// ホバーで強調する選択プレビュー（Issue #34、ADR-0042）。クリックもここの索引で拾う。
    hover: Hover,
    /// 選択の段階で、作図領域を主ボタンで押している間の状態。
    rect_drag: Option<RectDrag>,
    /// パネルの入力欄を使っている間に押したか。欄を閉じるだけのクリックでは、囲みを始めない。
    leaves_field: bool,
    /// このフレームの頭で、何かの一覧（ポップアップ）が開いていたか。
    popup_was_open: bool,
    /// いま押しているボタンは、離すまで作図領域の操作に使わない（[`CadApp::press_is_spent`]）。
    press_spent: bool,
    /// いまの中ドラッグを、離すまでパンに使わない（同じ所で決める）。
    pan_spent: bool,
    /// いまの主ボタンのドラッグは、離しても何もしない。
    ///
    /// - グリップの上で押した … ドラッグを始めた時点で掴んでいる。確定は次のクリック
    ///   （Issue #30 ユーザー判断 2）
    /// - 作図領域の外で押した … 作図領域への操作ではない（Issue #140）
    ignore_release: bool,
    /// このフレームの頭で、パネルの値の欄の上でボタンを押したままだったか。
    is_value_held: bool,
    /// 作図領域の右ボタンと、右クリックのメニュー（Issue #116、ADR-0052）。
    context_menu: ContextMenu,
    /// 届いた貼り付けと、待っている貼り付け。
    incoming: clipboard::Incoming,
    /// 文字の入力欄（Issue #10、ADR-0058）。
    text_editor: TextEditor,
    /// コマンドとキーの一覧の窓（Issue #134）。
    help: HelpWindow,
    /// このフレームで `HELP` を頼まれたか。
    opens_help: bool,
    hatch_bar: HatchBar,
    /// 枠のドラッグ（文字の折り返しの幅）で、押した所。
    box_from: Option<Point2>,
    /// なぞって指している途中の跡（TRIM / EXTEND）。押したときから、離すまで。
    trace: Option<Trace>,
    /// 前のクリックのとき、コマンドを実行していなかったか。コマンドの最後のクリックに続けて押したのを、
    /// ダブルクリックにも、置いた図形を選ぶ・掴むクリックにもしない。
    idle_click: bool,
    /// 文字を打ち終えたときのマウスの位置。動かすか、次に何か打つまで。
    typed_at: Option<egui::Pos2>,
    /// 直近フレームのカーソル位置（モデル座標）。
    cursor_model: Option<Point2>,
    /// 選択肢の `Enter` をボタンで押した所（[`Self::notice_stir`]）。
    rest_at: Option<egui::Pos2>,
    /// 読み込めた日本語フォントの情報。読み込めなかった場合は `None`。
    font_status: Option<String>,
    /// 描画時間の実測。
    draw_timer: DrawTimer,
    /// 描画時間をステータスバーに出すか（[`FRAME_STATS`]）。
    frame_stats: bool,
    /// 起動直後に一度だけ図面範囲へフィットさせるためのフラグ。
    initialized: bool,
    /// 全体表示にしている最中（Issue #113・#121）。
    fitting: Option<Fitting>,
    /// 起動時にウィンドウを最大化する要求の進み具合。
    maximize: Maximize,
    /// ステータスバーの座標の欄の文字数。一度広がったら縮めない（[`coord_width_for`]）。
    coord_width: usize,
}

impl CadApp {
    /// 初期状態のアプリを作る。
    #[must_use]
    pub fn new(font_status: Option<String>) -> Self {
        let snap = SnapState::new();
        let hover = Hover::sharing(snap.nearby().clone());
        // 小さい文字を初めて描くときに、画面が引っ掛からないように。始められなくても、描くときに作られる。
        let _ = std::thread::Builder::new().spawn(cad_core::text::font::prepare_small_glyphs);
        Self {
            doc: Document::new(),
            viewport: Viewport::default(),
            views: ViewHistory::default(),
            session: Session::new(),
            snap,
            drafting: Drafting::new(),
            grid: Grid {
                is_shown: true,
                snaps: false,
            },
            shift_flip: false,
            resolved: ResolvedInstances::new(),
            layer_panel: LayerPanel::new(),
            component_panel: ComponentPanel::new(),
            properties_panel: PropertiesPanel::new(),
            side: SideColumn::default(),
            ribbon: Ribbon::new(),
            files: FileOps::new(),
            recent: RecentFiles::default(),
            settings_store: SettingsStore::default(),
            autosave: Autosave::default(),
            hidden_since: None,
            window: WindowState::default(),
            title: String::new(),
            quitting: false,
            snapped: None,
            hover,
            rect_drag: None,
            leaves_field: false,
            ignore_release: false,
            is_value_held: false,
            popup_was_open: false,
            press_spent: false,
            pan_spent: false,
            context_menu: ContextMenu::default(),
            incoming: clipboard::Incoming::default(),
            help: HelpWindow::default(),
            opens_help: false,
            text_editor: TextEditor::default(),
            hatch_bar: HatchBar::default(),
            box_from: None,
            trace: None,
            idle_click: false,
            typed_at: None,
            cursor_model: None,
            rest_at: None,
            font_status,
            draw_timer: DrawTimer::new(),
            frame_stats: std::env::var_os(FRAME_STATS).is_some_and(|v| v == "1"),
            initialized: false,
            fitting: None,
            maximize: Maximize::Done,
            coord_width: COORD_MIN_WIDTH,
        }
    }

    /// 図面を GPU の頂点バッファに置いて描く（ADR-0092）。用意できなければ、今までの描き方のままで `false`。
    pub fn use_gpu(&mut self, state: &eframe::egui_wgpu::RenderState) -> bool {
        let gpu = render::Gpu::new(state);
        let is_ready = gpu.is_some();
        self.resolved.use_gpu(gpu);
        is_ready
    }

    /// 三角形が多すぎて間引き始めたら、知らせる。黙って欠けた絵を見せない。
    fn tell_thinned(&mut self, ctx: &egui::Context) {
        let has_begun = ctx.with_plugin(|limit: &mut render::TriangleLimit| limit.take_begun());
        if has_begun == Some(true) {
            // MOVE のたびに間引くこともある。同じ知らせで履歴を埋めない。
            let cmdline = &mut self.session.cmdline;
            cmdline.warn_moving_down(THINNED.to_owned());
        }
    }

    /// 利用者のファイルを使う（起動時に `main.rs` が呼ぶ）。覚えていた設定を反映する。
    ///
    /// 呼ばなければ何も読み書きしない（テストはこれ）。
    pub fn use_storage(&mut self, storage: Storage) {
        let Storage {
            settings_store,
            settings,
            notes,
            recent,
            autosave,
            recovery,
        } = storage;
        self.settings_store = settings_store;
        self.recent = recent;
        self.autosave = autosave;
        self.files.protect(self.autosave.place());
        self.apply_settings(&settings);
        if let Some(recovery) = recovery {
            self.files.offer(recovery);
        }
        for note in notes {
            self.session.cmdline.info(note);
        }
    }

    /// 起動時の失敗をコマンドラインの履歴に出す（`main.rs` が呼ぶ）。
    pub fn report_error(&mut self, text: &str) {
        self.session.cmdline.error(text);
    }

    pub(crate) fn apply_settings(&mut self, s: &Settings) {
        self.snap.set_enabled(s.osnap);
        self.snap.set_modes(s.osnap_modes);
        self.drafting.set(drafting::Mode::Ortho, s.ortho);
        self.drafting.set(drafting::Mode::Polar, s.polar);
        self.grid = Grid {
            is_shown: s.grid,
            snaps: s.grid_snap,
        };
        self.session.cmdline.set_assists(s.dynamic_input, s.hint);
        self.session.set_tool_settings(s.tools);
        self.autosave.configure(s);
        let desk = self.files.print();
        desk.set_settings(Purpose::Print, s.print.clone());
        desk.set_settings(Purpose::Export, s.export.clone());
        if self.layer_panel.is_open() != s.layer_panel {
            self.layer_panel.toggle();
        }
        if self.properties_panel.is_open() != s.properties_panel {
            self.properties_panel.toggle();
        }
        if self.component_panel.is_open() != s.component_panel {
            self.component_panel.toggle();
        }
        self.side.set_layout(s.side);
        self.session.cmdline.set_history_rows(s.history_rows);
        self.window = WindowState {
            size: egui::vec2(s.window_width, s.window_height),
            maximized: s.maximized,
        };
        self.maximize = if s.maximized {
            Maximize::FirstFrame
        } else {
            Maximize::Done
        };
    }

    pub(crate) fn current_settings(&self) -> Settings {
        Settings {
            osnap: self.snap.is_enabled(),
            osnap_modes: self.snap.modes(),
            ortho: self.drafting.is_on(drafting::Mode::Ortho),
            polar: self.drafting.is_on(drafting::Mode::Polar),
            grid: self.grid.is_shown,
            grid_snap: self.grid.snaps,
            dynamic_input: self.session.cmdline.is_dynamic(),
            hint: self.session.cmdline.is_hint_enabled(),
            layer_panel: self.layer_panel.is_open(),
            properties_panel: self.properties_panel.is_open(),
            component_panel: self.component_panel.is_open(),
            side: self.side.layout(),
            history_rows: self.session.cmdline.history_rows(),
            window_width: self.window.size.x,
            window_height: self.window.size.y,
            maximized: self.window.maximized,
            tools: self.session.tool_settings(),
            autosave: self.autosave.is_on(),
            autosave_interval: self.autosave.interval(),
            print: self.files.print_settings(Purpose::Print),
            export: self.files.print_settings(Purpose::Export),
        }
    }

    /// 起動時の最大化を、最初のフレームの後に 1 回だけ頼み、効くのを待つ。
    fn request_maximize(&mut self, ctx: &egui::Context, maximized: bool, now: f64) {
        self.maximize = match self.maximize {
            Maximize::FirstFrame => Maximize::Request,
            Maximize::Request => {
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
                Maximize::Waiting { since: now }
            }
            Maximize::Waiting { since } if maximized || now - since >= MAXIMIZE_WAIT_SECONDS => {
                Maximize::Done
            }
            other => other,
        };
        if self.maximize != Maximize::Done {
            ctx.request_repaint();
        }
    }

    /// ウィンドウの状態を覚え、変わった設定が落ち着いていたら書く。
    fn remember_settings(&mut self, ctx: &egui::Context) {
        let (maximized, resizable, now) = ctx.input(|i| {
            let v = i.viewport();
            let maximized = v.maximized.unwrap_or(false);
            let hidden = v.fullscreen.unwrap_or(false) || v.minimized.unwrap_or(false);
            (maximized, !maximized && !hidden, i.time)
        });
        self.request_maximize(ctx, maximized, now);
        // 最大化を待っている間の状態で、覚えている値を上書きしない。
        let resizable = resizable && self.maximize == Maximize::Done;
        if self.maximize == Maximize::Done {
            self.window.maximized = maximized;
        }
        // 最大化中の大きさは覚えない（最大化を解いたときに戻る大きさを残す）。
        if resizable {
            // Wayland では `inner_rect` が取れないので、描画の範囲から測る。
            let size = ctx.viewport_rect().size() * ctx.zoom_factor();
            if size.x >= MIN_WINDOW[0] && size.y >= MIN_WINDOW[1] {
                self.window.size = size.round();
            }
        }
        let (note, wait) = self.settings_store.tick(self.current_settings(), now);
        if let Some(note) = note {
            self.session.cmdline.info(note);
        }
        if let Some(wait) = wait {
            ctx.request_repaint_after(Duration::from_secs_f64(wait));
        }
    }

    /// 図形の範囲。見えている図形だけで決める。1 つも見えていなければ、隠れているものも全部で決める。
    ///
    /// 隠したレイヤの図形も数えると、見えているものが画面の隅に小さく出る（ADR-0077）。
    fn drawing_bounds(&self) -> Aabb {
        let shown = self.doc.shown_bbox();
        if shown.is_empty() {
            self.doc.bbox()
        } else {
            shown
        }
    }

    /// 全体表示で収める範囲。空なら視点を変えない。
    fn fit_bounds(&self, to: FitTo) -> Aabb {
        let shapes = self.drawing_bounds();
        match to {
            FitTo::Shapes => shapes,
            FitTo::Extents if !shapes.is_empty() => shapes,
            FitTo::Extents | FitTo::All => default_drawing_limits().union(shapes),
        }
    }

    /// 全体表示にする。作図領域の大きさが落ち着くまで、[`Self::keep_fitting`] が合わせ直す。
    fn fit(&mut self, to: FitTo) {
        self.viewport.zoom_to_fit(self.fit_bounds(to), FIT_MARGIN);
        self.fitting = Some(Fitting::new(to));
    }

    fn apply_view_action(&mut self, action: ViewAction) {
        if let ViewAction::PrintArea(area) = action {
            let view = self.viewport.visible_model_rect();
            self.files.print().picked(Some(area), view);
            return;
        }
        // 視点をほかへ動かしたら、前の全体表示には戻さない。
        self.fitting = None;
        let now = View::of(&self.viewport);
        match action {
            ViewAction::Pan(_) | ViewAction::ZoomAt { .. } => self.views.before_moving(now),
            ViewAction::Previous => {}
            _ => self.views.before_jump(now),
        }
        match action {
            ViewAction::Pan(delta) => self.viewport.pan_px(delta),
            ViewAction::ZoomAt { anchor, factor } => self.viewport.zoom_about(anchor, factor),
            ViewAction::ZoomExtents => self.fit(FitTo::Extents),
            ViewAction::ZoomAll => self.fit(FitTo::All),
            ViewAction::ZoomWindow(b) => self.viewport.zoom_to_fit(b, 0.0),
            ViewAction::ZoomTo(b) => self.viewport.zoom_to_fit(b, FIT_MARGIN),
            ViewAction::ZoomBy(factor) => {
                let middle = self.viewport.rect().center();
                self.viewport.zoom_about(middle, factor);
            }
            ViewAction::PanBy(v) => self.viewport.pan_px(self.viewport.model_to_screen_vec(v)),
            ViewAction::Previous => match self.views.back(now) {
                Some(view) => view.show_in(&mut self.viewport),
                None => self.session.cmdline.info(NO_PREVIOUS_VIEW),
            },
            ViewAction::PrintArea(_) => {}
            ViewAction::Reveal(b) => {
                let seen = self.viewport.visible_model_rect();
                if seen.contains_aabb(&b) {
                    return;
                }
                // いまの倍率で収まるなら、倍率は変えずに動かすだけにする。
                if b.width() < seen.width() && b.height() < seen.height() {
                    let from = self.viewport.model_to_screen(b.center());
                    let middle = self.viewport.rect().center();
                    self.viewport.pan_px(middle - from);
                } else {
                    self.viewport.zoom_to_fit(b, FIT_MARGIN);
                }
            }
        }
    }

    // ---- UI ---------------------------------------------------------------

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            // 座標は小数点以下 4 桁で表示する。欄の幅は 12 文字（±999999.9999）から始め、
            // それより大きい座標が出たら広げて、そのあとは縮めない（PR #39）。
            self.coord_width = coord_width_for(self.coord_width, self.cursor_model);
            let w = self.coord_width;
            let coords = match self.cursor_model {
                Some(p) => format!("X {:>w$}  Y {:>w$}", fmt_num(p.x), fmt_num(p.y)),
                None => format!("X {:>w$}  Y {:>w$}", "-", "-"),
            };
            // 情報表示は文字を選ばせない（乗せても I ビームにしない。ほかの部品とそろえる）。
            ui.add(egui::Label::new(egui::RichText::new(coords).monospace()).selectable(false));
            ui.separator();
            // 切り替え部品（OSNAP / ORTHO / POLAR / DYN）は座標の直後に置く（Issue #38）。
            let separator_width = self.status_toggles(ui);

            // 情報表示。幅が足りなければ右から順に、区切り線ごと省く（文字の途中で切らない）。
            // 作図中に見るレイヤと選択を先にして、最後まで残す（Issue #38 / PR #39）。
            let layer_name = self
                .doc
                .layers()
                .get(self.doc.layers().current())
                .map_or("?", |l| l.name.as_str());
            // 長いレイヤ名は省略して後ろの項目を押し出さない。全文はツールチップで見せる。
            let short_name = ellipsize(layer_name, STATUS_NAME_MAX_CHARS);
            let hidden = hidden_count(&self.doc);
            let layer_texts = layer_status::texts(&short_name, hidden);
            let hides = hidden > 0;
            let layer_tooltip = (short_name != layer_name).then(|| format!("レイヤ {layer_name}"));
            let end_edit = self.status_modes(ui, separator_width, &layer_texts[0]);
            // 枚数を書いたせいで「選択」が消えないように、入る長さのものにする。選択の数は 3 桁ぶん見ておく。
            let room = ui.available_width() - text_width(ui, "選択 000") - separator_width;
            let fits = layer_texts.iter().find(|t| text_width(ui, t) <= room);
            let layer_text = fits.or(layer_texts.last()).cloned().unwrap_or_default();
            // 枚数を書く幅も無いときは、せめて色で気づけるようにする。
            let only_name = hides && layer_texts.last() == Some(&layer_text);
            let mut items = vec![
                InfoItem {
                    tooltip: if hides {
                        Some(format!(
                            "現在レイヤ {layer_name}（{hidden} 枚を非表示）\n\
                             クリックすると、隠れているレイヤを表示できます"
                        ))
                    } else {
                        layer_tooltip
                    },
                    is_button: hides,
                    color: only_name.then_some(MODE_COLOR),
                    ..InfoItem::new(layer_text)
                },
                self.selection_item(),
            ];
            items.extend(self.total_items());
            items.extend([
                InfoItem::new(format!("要素 {}", self.doc.entities().len())),
                self.width_item(),
            ]);
            if self.font_status.is_none() {
                // フォントが無いとこの文言自体が □ になるので、英語も併記する。
                items.push(InfoItem {
                    color: Some(egui::Color32::from_rgb(0xff, 0x70, 0x43)),
                    ..InfoItem::new("日本語フォント未検出 (Japanese font not found)".to_owned())
                });
            }
            // 開発者向けの情報。数値は固定幅にして、境目の幅でフレームごとに出たり消えたりしない
            // ようにする。
            if self.frame_stats {
                let (avg, max) = self.draw_timer.stats_ms();
                items.push(InfoItem::new(format!(
                    "描画 平均{avg:>6.2}ms 最大{max:>6.2}ms"
                )));
            }
            let layer_button = show_while_fits(ui, items, separator_width);
            let act = layer_button.and_then(|button| {
                let isolated = self.session.can_restore_layers(&self.doc);
                layer_status::menu(&button, isolated, &self.doc)
            });
            if act.is_some() || end_edit {
                self.leave_parameter(ui.ctx());
            }
            if let Some(act) = act {
                self.session.layer_act(act, &mut self.doc);
            }
            if end_edit {
                self.session
                    .start_command_from_ui(EXIT_COMMAND, &mut self.doc);
                self.drain_session_actions();
            }
        });
    }

    /// 作図領域の左端から右端までの、図面の長さ。拡大の具合を、図形の寸法と比べられる数で伝える。
    fn width_item(&self) -> InfoItem {
        let width = self.viewport.visible_model_rect().width();
        InfoItem {
            tooltip: Some(
                "作図領域の左端から右端までの長さ（図面の単位）。拡大すると小さくなります"
                    .to_owned(),
            ),
            ..InfoItem::new(format!("画面の幅 {}", rounded(width)))
        }
    }

    /// ステータスバーの「選択」の項目。選択数が多くてグリップを出していないときは、そう添える
    /// （Issue #30 ユーザー判断 4）。
    fn selection_item(&self) -> InfoItem {
        let n = self.session.selection.len();
        if self.session.grips_suppressed(&self.doc) {
            InfoItem {
                tooltip: Some(format!(
                    "グリップは選択が {MAX_GRIPS} 個以下のときだけ出ます（グループは 1 個と数えます）",
                    MAX_GRIPS = crate::session::MAX_GRIP_SELECTION
                )),
                ..InfoItem::new(format!("選択 {n}（グリップなし）"))
            }
        } else {
            InfoItem::new(format!("選択 {n}"))
        }
    }

    /// 選んだ図形の、長さと面積の合計。
    fn total_items(&mut self) -> impl Iterator<Item = InfoItem> {
        let selection = &self.session.selection;
        let totals = self.properties_panel.totals(&self.doc, selection);
        let texts = [totals.length_status(), totals.area_status()];
        texts.into_iter().flatten().map(|(text, tooltip)| InfoItem {
            tooltip: Some(tooltip),
            ..InfoItem::new(text)
        })
    }

    /// `history_room` … 履歴に使ってよい高さ [px]。
    fn command_area(&mut self, ui: &mut egui::Ui, history_room: f32) {
        self.session.follow_drawing(&self.doc);
        let prompt = self.session.prompt();
        self.session.cmdline.set_note(self.session.aim_note());
        let more = self.session.more_choices();
        let pressable = self.session.text_entry().is_none() && !self.files.is_modal();
        let on_canvas = self.session.enter_needs_cursor();
        self.session.cmdline.set_choices(more, pressable, on_canvas);
        let pressed = self.session.cmdline.show_bottom(ui, &prompt, history_room);
        if let Some(act) = pressed {
            self.leave_parameter(ui.ctx());
            self.press_choice(&act);
            ui.ctx().request_repaint();
        }
        // 動的入力がオンなら入力欄はカーソル横にあり、まだ描いていない。
        // 確定はそちらを描いたあと（`dynamic_input_area`）で行う。
        if !self.session.cmdline.frame_is_dynamic() {
            // 打った文字は、入力欄を描いたときに入る。
            self.session.cmdline.set_answer(self.session.typed_answer());
            self.session.cmdline.show_answer_below(ui);
            let submission = self.session.cmdline.finish_frame();
            self.apply_typed(ui.ctx(), submission);
        }
    }

    /// 選択肢を押した所からマウスが動いたら、`Session` に伝える。手の震えは数えない。
    fn notice_stir(&mut self, ctx: &egui::Context) {
        const SLOP: f32 = 6.0;
        let pos = ctx.input(|i| i.pointer.latest_pos());
        let Some(pos) = pos.filter(|_| self.session.is_resting()) else {
            self.rest_at = None;
            return;
        };
        if self.rest_at.get_or_insert(pos).distance(pos) > SLOP {
            self.session.stir();
        }
    }

    /// プロンプトの選択肢を押した。
    fn press_choice(&mut self, act: &crate::cmdline::options::Act) {
        self.session.press_choice(act, &mut self.doc);
        self.drain_session_actions();
    }

    /// カーソル横の入力欄を描き、確定操作を実行する（動的入力がオンのときだけ）。
    ///
    /// キャンバスの矩形とマウス位置が要るので、キャンバスを描いたあとに呼ぶ。
    fn dynamic_input_area(&mut self, ctx: &egui::Context) {
        if !self.session.cmdline.frame_is_dynamic() {
            return;
        }
        // キャンバスでのクリックでツールが進んでいるかもしれないので、ここで取り直す。
        self.session.follow_drawing(&self.doc);
        let prompt = self.session.prompt();
        let tool_active = self.session.has_active_tool();
        // 寸法入力の欄のライブ値。固定をかけた後のカーソル（＝ラバーバンドの先）から測る。
        let dimension = if self.session.takes_distance() {
            let distance = self.session.distance_now(self.cursor_model, &self.doc);
            Some(distance.map(|length| crate::cmdline::dimension::DimValues {
                length: Some(length),
                ..Default::default()
            }))
        } else {
            let kind = self.session.dimension_kind();
            let base = self.session.dimension_base();
            base.map(|base| self.cursor_model.map(|c| kind.live(base, c)))
        };
        let hint_stage = self.session.hint_stage().map(|stage| {
            let mut assists = self.hint_assists();
            assists.beside_line = assists.osnap == Some(SnapStatus::On)
                && self.session.cmdline.is_hint_enabled()
                && self.misses_line();
            (stage, assists)
        });
        self.session.cmdline.set_hint_stage(hint_stage);
        self.session.cmdline.set_note(self.session.aim_note());
        self.session.cmdline.set_answer(self.session.typed_answer());
        self.session.cmdline.show_floating(
            ctx,
            &prompt,
            self.viewport.rect(),
            tool_active,
            dimension,
        );
        let submission = self.session.cmdline.finish_frame();
        if submission != Submission::None {
            // キャンバスはもう描き終えているので、確定の結果（ラバーバンドや新しい図形）は
            // 次のフレームで描かれる。その次のフレームを待たせずに確実に起こす。
            ctx.request_repaint();
        }
        self.apply_typed(ctx, submission);
    }

    /// ヒントの 2 行目に出す作図補助の状態（Issue #27 段階 2）。**効く段階のものだけ**、
    /// **実際に効いている状態**（Shift の一時反転・直交の優先を反映した後）で返す。
    ///
    /// スナップは点の入力を待っている段階（図形を指す段階を除く。`canvas` の `snap_wanted` と同じ条件）。
    /// ただし、次の 1 点の種類を絞っている間は F3 に関係なく絞った種類が効くので、出さない。
    /// 直交・極は基準点のある点の指定（`Session::tracking_base`）で効く。
    fn hint_assists(&self) -> crate::cmdline::actions::Assists {
        let snap_wanted = self.session.wants_snap() && self.session.snap_once().is_none();
        let grid = self.grid_applies();
        let now = self.drafting_now();
        let ortho = now.is_on(drafting::Mode::Ortho);
        crate::cmdline::actions::Assists {
            osnap: snap_wanted.then(|| self.snap.status()),
            // 図形の索引を使うので、`misses_line` で別に求める。
            beside_line: false,
            grid,
            tracking: self
                .session
                .tracking_base()
                .map(|_| crate::cmdline::actions::Tracking {
                    ortho,
                    polar: now.is_on(drafting::Mode::Polar),
                    shift: self.shift_flip_active(),
                }),
        }
    }

    /// 線を指しているのに、最近点がオフなので吸い付いていないか。クリックすると、線からわずかにずれた点が入る。
    fn misses_line(&mut self) -> bool {
        self.snapped.is_none()
            && !self.snap.modes().is_enabled(SnapKind::Nearest)
            && self
                .session
                .unsnapped()
                .is_some_and(|at| self.snap.points_at_shape(&self.doc, at, &self.viewport))
    }

    /// オブジェクトスナップを切り替え、履歴に残す。
    fn toggle_osnap(&mut self) {
        self.snap.toggle();
        let state = if self.snap.is_enabled() { "ON" } else { "OFF" };
        self.session
            .cmdline
            .info(format!("オブジェクトスナップ: {state}"));
    }

    /// 直交モード・極トラッキングを切り替え、履歴に残す。他方は変えない（ADR-0038）。
    fn toggle_drafting(&mut self, mode: drafting::Mode) {
        let msg = self.drafting.toggle(mode);
        self.session.cmdline.info(msg);
    }

    /// グリッドの表示か、グリッドへの吸い付きを切り替え、履歴に残す。
    fn toggle_grid(&mut self, switch: grid::Switch) {
        let spacing = render::grid_spacing(&self.viewport);
        self.session.cmdline.info(self.grid.toggle(switch, spacing));
    }

    /// 一覧の窓で押した、切り替えのキーの行。キーを押したのと同じことをする。
    fn press_switch(&mut self, key: egui::KeyboardShortcut) {
        let drafting = drafting::Mode::ALL.into_iter().find(|m| m.key() == key);
        let grid = grid::Switch::ALL.into_iter().find(|s| s.key() == key);
        if let Some(mode) = drafting {
            self.toggle_drafting(mode);
        } else if let Some(switch) = grid {
            self.toggle_grid(switch);
        } else if key == shortcuts::OSNAP {
            self.toggle_osnap();
        } else if key == shortcuts::DYNAMIC_INPUT {
            self.toggle_dynamic_input();
        } else if key == shortcuts::FULL_HISTORY {
            self.session.cmdline.toggle_full_history();
        }
    }

    /// 点を指すとき、グリッドに吸い付く設定で、いまの段階でも効くか。
    fn grid_applies(&self) -> bool {
        use crate::snap::SnapOnce;
        let is_aimed = matches!(self.session.snap_once(), Some(SnapOnce::Only(_)));
        self.grid.snaps && self.session.wants_snap() && !is_aimed && !self.session.has_set_length()
    }

    /// `raw`（スナップ前のカーソル）で点を指すとき、吸い付くグリッドの間隔。吸い付かないなら `None`。
    fn grid_step(&mut self, raw: Point2) -> Option<f64> {
        // 図形の上かは、吸い付く前の位置で決める。
        self.session.set_on_grid(false);
        if self.snapped.is_some() || !self.grid_applies() {
            return None;
        }
        // 図形を指してもよい段階（DIM など）で図形の上にいるなら、指した図形から離さない。
        let tolerance = self.viewport.px_to_model_len(PICK_RADIUS_PX);
        let on_shape = self.session.takes_shapes()
            && matches!(
                self.session
                    .click_target(raw, tolerance, false, &self.doc, self.hover.picker()),
                ClickTarget::Entity { .. }
            );
        self.session.set_on_grid(!on_shape);
        (!on_shape).then(|| render::grid_spacing(&self.viewport))
    }

    /// Shift の一時反転を受け付けるかを、フレームの頭で決める（Issue #36、ADR-0049）。
    ///
    /// コマンドラインがキーの持ち主で（パネルの欄の編集中・未保存確認のモーダル中でない。
    /// ADR-0035）、変換中でないときだけ。IME の操作や名前の入力で Shift を押しても、
    /// 作図の拘束は変えない。`begin_frame` の後に呼ぶ（持ち主と変換中はそこで決まる）。
    fn shift_flip_for_frame(&self, ctx: &egui::Context) -> bool {
        let cmdline = &self.session.cmdline;
        ctx.input(|i| i.modifiers.shift) && cmdline.owns_keys() && !cmdline.is_composing()
    }

    /// Shift の一時反転がいま効いているか。基準点のある点の指定中（グリップを掴んでいる間を含む）だけ。
    ///
    /// 待機中・選択待ち・図形を指す段階には基準点が無いので、そこでの Shift は今までどおり
    /// 「選択から外す」「グリップを無視する」として働き、ステータスバーも変えない。
    fn shift_flip_active(&self) -> bool {
        self.shift_flip && self.session.tracking_base().is_some()
    }

    /// いま拘束に使う直交・極の状態。Shift の一時反転が効いていれば直交だけを反転した写し。
    fn drafting_now(&self) -> Drafting {
        if self.shift_flip_active() {
            self.drafting.with_ortho_flipped()
        } else {
            self.drafting
        }
    }

    /// スナップ前のカーソル（モデル座標）から、ラバーバンドとクリックに使う点を決める。
    /// スナップの吸着 → 直交 → 極 → グリッドの順（ADR-0038・0072）。寸法入力の固定はこの後に `Session` がかける。
    /// Shift の一時反転（Issue #36）もここで効かせるので、ラバーバンド・クリック・直接距離入力・
    /// 寸法入力の欄の向きがそろう。
    fn track(&mut self, raw: Point2) -> drafting::Tracked {
        let step = self.grid_step(raw);
        let now = self.drafting_now();
        let tracked = self.track_heading(raw);
        let Some(step) = step else {
            return tracked;
        };
        let values = self.session.dimension_values();
        let fixed = self
            .session
            .dimension_base()
            .zip(values.and_then(|v| v.angle_deg));
        // 半径のように長さだけを使うなら、向きはカーソルのまま、長さを合わせる。
        let measured = self.session.length_from(tracked.point).map(|base| {
            let angle_deg = (tracked.point - base).angle().to_degrees();
            (base, angle_deg)
        });
        let heading = match (measured.or(fixed), self.session.tracking_base()) {
            (Some((base, angle_deg)), _) => grid::Heading::Fixed { base, angle_deg },
            (None, Some(base)) if now.is_on(drafting::Mode::Ortho) => {
                grid::Heading::Tracked { base }
            }
            _ => grid::Heading::Free,
        };
        grid::snap(tracked, heading, step)
    }

    /// [`Self::track`] のうち、グリッドに合わせる前まで。
    fn track_heading(&self, raw: Point2) -> drafting::Tracked {
        drafting::track_cursor(
            self.drafting_now(),
            &self.session,
            &self.viewport,
            self.snapped.map(|s| s.point),
            raw,
        )
    }

    /// 動的入力を切り替え、履歴に残す。
    fn toggle_dynamic_input(&mut self) {
        let state = if self.session.cmdline.toggle_dynamic() {
            "ON"
        } else {
            "OFF"
        };
        self.session.cmdline.info(format!("動的入力: {state}"));
    }

    /// ヒント（動的入力のそばの説明、Issue #27）を切り替え、履歴に残す。
    fn toggle_hint(&mut self) {
        let state = if self.session.cmdline.toggle_hint() {
            "ON"
        } else {
            "OFF"
        };
        self.session.cmdline.info(format!("ヒント: {state}"));
    }

    /// ステータスバーの `HINT`（Issue #27、ADR-0048）。`DYN` と同じ見せ方で、クリックで切り替える。
    ///
    /// 動的入力がオフの間はヒントを出さないが、切り替え自体はできる（オンに戻したときに効く）。
    /// そのあいだ `HINT` は ON の色を薄くし、ツールチップで「今は出ない」ことを伝える
    /// （ON の色のままだと「オンなのに出ない」と迷う。PR #100 の操作レビュー）。
    fn hint_toggle(&mut self, ui: &mut egui::Ui) {
        let dynamic = self.session.cmdline.is_dynamic();
        let text = if self.session.cmdline.is_hint_enabled() {
            let color = if dynamic {
                render::ON_COLOR
            } else {
                render::ON_COLOR.gamma_multiply(HINT_DORMANT_OPACITY)
            };
            egui::RichText::new("HINT").monospace().color(color)
        } else {
            egui::RichText::new("hint")
                .monospace()
                .color(ui.visuals().weak_text_color())
        };
        let clicked = status_toggle::show(ui, text)
            .on_hover_text(if dynamic {
                "ヒント（カーソル横の入力欄のそばに出るコマンドの説明）の ON/OFF\n\
                 動的入力（DYN）がオンのときだけ出ます"
            } else {
                "ヒント（カーソル横の入力欄のそばに出るコマンドの説明）の ON/OFF\n\
                 動的入力（DYN）がオフなので、今は出ません"
            })
            .clicked();
        if clicked {
            self.toggle_hint();
        }
    }

    /// コマンドラインで確定された操作を実行する。
    fn apply_submission(&mut self, submission: Submission) {
        if submission == Submission::None {
            return;
        }
        self.session.handle_submission(submission, &mut self.doc);
        self.drain_session_actions();
    }

    /// コマンドが出したビュー操作と UI 要求（パネルの開閉・ファイル操作）を処理する。
    ///
    /// コマンドラインからでもリボンからでもキーからでも、始まった（進んだ・戻った）コマンドの
    /// 後始末は同じ。
    fn drain_session_actions(&mut self) {
        // 掴んでいるスナップを放す。垂線の足は直前の点から決まるので、1 手戻って直前の点が
        // 変わったのに掴んだままだと、前の点から下ろした足に吸い付き続ける（ADR-0052）。
        // クリックで点を指定したときに放すのと同じ。
        self.snap.release();
        for action in self.session.take_view_actions() {
            self.apply_view_action(action);
        }
        for action in self.session.take_ui_actions() {
            match action {
                UiAction::ToggleLayerPanel => self.toggle_panel(Part::Layers),
                UiAction::ToggleComponentPanel => self.toggle_panel(Part::Components),
                UiAction::TogglePropertiesPanel => self.toggle_panel(Part::Properties),
                UiAction::OpenHelp => self.opens_help = true,
                UiAction::File(a) => self.request_file(PendingAction::Run(a)),
            }
        }
    }

    fn canvas(&mut self, ui: &mut egui::Ui) {
        let (response, painter) =
            ui.allocate_painter(ui.available_size(), egui::Sense::click_and_drag());
        if response.rect != self.viewport.rect() {
            // カーソルが作図領域の外になりうる。ステータスバーは先に描いてあるので、もう 1 回描かないと、
            // 次に何か起きるまで前の座標が残る。
            ui.ctx().request_repaint();
        }
        self.viewport.set_rect(response.rect);

        // 初回だけ図面範囲へ合わせる。以降はユーザーの操作に任せる。
        if !self.initialized && response.rect.width() > 0.0 {
            self.initialized = true;
            match &mut self.fitting {
                // 引数で渡されたファイルが空なら、既定の図面範囲を見せる。
                Some(opened) => opened.to = FitTo::Extents,
                None => self.fit(FitTo::All),
            }
        }
        self.keep_fitting(ui, response.rect);

        let spent = self.press_is_spent(&response, ui);
        self.views.set_time(ui.input(|i| i.time));
        for action in input::collect_view_actions(&response, ui, &self.viewport, self.pan_spent) {
            self.apply_view_action(action);
        }

        // F3 で OSNAP を切り替える。コマンドラインより先に取る必要はないが、
        // TextEdit は F3 を消費しないのでここで拾って問題ない。
        // モーダル（未保存確認・ファイルダイアログ待ち）が出ている間はどちらも扱わない（Issue #24・#98）。
        // 文字を打っている間も扱わない（打っている人には、図面の設定が変わったのが見えない）。
        let modal = self.files.is_modal() || self.session.text_entry().is_some();
        if !modal && ui.input_mut(|i| i.consume_shortcut(&shortcuts::OSNAP)) {
            self.toggle_osnap();
        }
        // F12 で動的入力を切り替える（AutoCAD と同じキー）。F3 と同じく TextEdit は消費しない。
        if !modal && ui.input_mut(|i| i.consume_shortcut(&shortcuts::DYNAMIC_INPUT)) {
            self.toggle_dynamic_input();
        }
        // F2 で履歴を全部見る。F3 と同じく TextEdit は消費しない。
        if !modal && ui.input_mut(|i| i.consume_shortcut(&shortcuts::FULL_HISTORY)) {
            self.session.cmdline.toggle_full_history();
        }
        let is_composing = drafting::is_composing_anywhere(ui);
        // F1 でコマンドとキーの一覧。もう一度押すと閉じる。
        if !modal && !is_composing && pressed_once(ui, &shortcuts::HELP) {
            self.help.toggle(ui.ctx());
        }
        // F8 で直交、F10 で極トラッキング（AutoCAD と同じキー）。F3 と同じく TextEdit は消費しない。
        // F7 / F9 はグリッド。モーダルが出ている間は F3 / F12 と同じく扱わない。
        if !modal && !is_composing {
            for mode in drafting::take_key_toggles(ui) {
                self.toggle_drafting(mode);
            }
            for switch in grid::Switch::ALL {
                if pressed_once(ui, &switch.key()) {
                    self.toggle_grid(switch);
                }
            }
        }

        // カーソル横の入力欄の基準。キャンバスの外にいる間は最後の位置に留める。
        if let Some(pos) = response.hover_pos() {
            self.session.cmdline.set_cursor_anchor(pos);
        }

        let raw_cursor = response
            .hover_pos()
            .map(|p| self.viewport.screen_to_model(p));

        self.notice_stir(ui.ctx());
        self.session.set_unsnapped(raw_cursor);

        // スナップは点の入力を待っているときだけ効かせる。
        // 選択操作中にマーカーが出ると邪魔になるため。
        // 図形を指す段階（TRIM / EXTEND / FILLET / CHAMFER など）でも効かせない。交点へ吸い付くと
        // 指した位置がずれ、TRIM がどちら側を切るか決められなくなる（ADR-0042）。
        let snap_wanted = self.session.wants_snap();
        self.snapped = match (raw_cursor, snap_wanted) {
            (Some(c), true) => self.snap.update_px(
                &self.doc,
                c,
                &self.viewport,
                self.session.snap_base(),
                self.session.snap_once(),
            ),
            _ => {
                self.snap.release();
                None
            }
        };

        self.session.set_snapped(self.snapped.map(|s| s.kind));
        // 吸着していればそれを実際のカーソル位置として扱う。吸着していなければ
        // 直交・極トラッキングとグリッドをかける。クリック（`place_point`）も同じ `track` を通す。
        let tracked = raw_cursor.map(|c| self.track(c));
        let cursor = tracked.map(|t| t.point);
        // 直接距離入力と寸法入力の向きは、この位置（固定をかける前）から決める。グリッドで基準点に重なった
        // ときだけ、合わせる前の位置を使う。
        self.session.set_cursor(cursor);
        self.session
            .set_toward(raw_cursor.map(|c| self.track_heading(c).point));
        // 寸法入力で固定した値（錠前）をかける。ラバーバンドはこの位置で描き、
        // クリックも同じ計算（`Session::constrain`）を通す（`place_point`）。
        self.cursor_model = cursor.map(|c| self.session.rubber_band(c));

        let active_drag = if spent {
            // メニューを閉じるために押したボタンも、離したことを知らせておく。
            self.context_menu.blocks_canvas(ui);
            None
        } else {
            self.handle_pointer(&response, ui)
        };
        self.session.forget_stale_window_start(&self.doc);
        let active_drag = active_drag.or_else(|| self.window_to_cursor(ui));

        // ---- 描画 ----
        // ホバーの強調と結果プレビューの計算も描画時間に入れる（Issue #34。1 万図形で重くならないかを見る）。
        let started = Instant::now();

        // クリックと同じ位置（`cursor_model`）・同じ拾い半径で、クリックしたら拾われるものを決める。
        // 選択のために押している間は、離したときに拾う所（押した所）のものを強調し続ける。
        // 矩形選択のドラッグ中は強調しない（離したら矩形で選ばれるので、乗せた図形とは関係ない）。
        // メニューが開いている間も強調しない（クリックしてもメニューが閉じるだけで、選ばれない）。
        let traced = self.trace.as_mut().filter(|t| t.is_moving);
        let hover_at = if active_drag.is_some() || self.context_menu.is_open() || traced.is_some() {
            None
        } else if let Some(press) = self.rect_drag {
            Some(self.viewport.screen_to_model(press.from))
        } else {
            self.cursor_model
        };
        let pick_tolerance = self.viewport.px_to_model_len(PICK_RADIUS_PX);
        let shift = ui.input(|i| i.modifiers.shift);
        self.hover
            .update(&self.session, &self.doc, hover_at, pick_tolerance, shift);
        self.session.set_pointed(self.hover.pointed());
        let now = ui.input(|i| i.time);
        // 模様の欄を使っている間は、最後に指していた所を塗って見せる。
        let shown_at = self
            .hatch_bar
            .point_for_preview(hover_at, ui.ctx(), &self.session);
        if let Some(wait) = self.session.follow_region(shown_at, &self.doc, now) {
            let wait = Duration::from_secs_f64(wait);
            ui.ctx().request_repaint_after(wait);
        }
        let traced = traced.map(|trace| {
            self.hover
                .update_trace(&self.session, &self.doc, trace, shift);
            &*trace
        });

        let background = ui.visuals().extreme_bg_color;
        painter.rect_filled(response.rect, 0.0, background);
        if self.grid.is_shown {
            render::draw_grid(&painter, &self.viewport, ui.visuals());
        }
        render::draw_origin_marker(&painter, &self.viewport);
        for Tinted { tint, kind } in self.session.tints(hover_at, &self.doc) {
            render::draw_tint(&painter, &self.viewport, &tint, kind);
        }
        // コンポーネントのパネルで値を引いている間の形（図面はまだ変えていない）。
        let pulled = self.component_panel.pulled(&self.doc);
        self.resolved.pose(pulled.clone());
        // ホバーの縁取りは図形の下に敷く。上に重ねると線の色（選択色・レイヤ色）が変わり、
        // 「もう選んだか」が乗せている間は見えなくなる（PR #63 の操作レビュー）。
        render::draw_hover(
            &painter,
            &self.doc,
            &self.viewport,
            self.hover.highlighted(),
            &mut self.resolved,
        );
        let held = self.session.held_parts(&self.doc);
        render::draw_held(&painter, &self.viewport, &self.doc, &held);
        let typing = self.session.text_entry();
        let replaced = || self.session.replaced(&self.doc);
        let hidden = typing.and_then(TextEntry::target).or_else(replaced);
        self.resolved.hide(hidden);
        // 種類を絞って、指した図形の離れた点へ吸い付いているとき。どの図形の点かを縁取りで見せる。
        let reaching = self.snapped.zip(response.hover_pos()).filter(|(s, at)| {
            let marker = self.viewport.model_to_screen(s.point);
            marker.distance(*at) > RELEASE_RADIUS_PX
        });
        if let Some((candidate, _)) = &reaching {
            render::draw_hover(
                &painter,
                &self.doc,
                &self.viewport,
                &[candidate.entity],
                &mut self.resolved,
            );
        }
        render::draw_entities(
            &painter,
            &self.doc,
            &self.viewport,
            &self.session.selection,
            &mut self.resolved,
            self.session.editing(),
            background,
        );
        if let Some(entry) = typing {
            render::draw_typing(&painter, &self.viewport, &self.doc, entry);
        }

        // TRIM / EXTEND の結果プレビュー（Issue #34 段階 2）。強調している図形をクリックしたら
        // 消える部分・伸びる部分。消える部分は下の線を消してから描くので、図形の後に描く。
        render::draw_entity_preview(
            &painter,
            &self.viewport,
            &self.doc,
            self.hover.entity_preview(),
            background,
        );
        // 大きすぎて決められないときは、仮の形の代わりに理由を出す。
        let (outcome, mut too_large) = match self.session.try_outcome(self.cursor_model, &self.doc)
        {
            Ok(outcome) => (outcome, None),
            Err(why) => (None, Some(why)),
        };
        render::draw_entity_preview(
            &painter,
            &self.viewport,
            &self.doc,
            outcome.as_ref(),
            background,
        );
        if let Some(trace) = traced {
            render::draw_trace(&painter, &self.viewport, trace.path());
        }

        // 置いた直後は、置いた文字の上に次の見本が重なって読めない。マウスを動かすまで出さない。
        let pointer = ui.input(|i| i.pointer.latest_pos());
        if self.session.text_entry().is_some() {
            self.typed_at = pointer;
        } else if self.typed_at != pointer || ui.input(has_typed) {
            self.typed_at = None;
        }
        let at = self.cursor_model.or(shown_at);
        let moved_by = self.session.moves_selection_by(at);
        let is_moving = moved_by.is_some_and(|by| {
            let selection = &self.session.selection;
            render::draw_moving(
                &painter,
                &self.viewport,
                &self.doc,
                selection,
                by,
                &mut self.resolved,
            )
        });
        if moved_by.is_none() {
            self.resolved.drop_moving();
        }
        let preview = if self.typed_at.is_some() || is_moving {
            Vec::new()
        } else {
            let shown = self.session.try_preview(at, &self.doc);
            shown.unwrap_or_else(|why| {
                too_large = Some(why);
                Vec::new()
            })
        };
        render::draw_preview(
            &painter,
            &self.viewport,
            &self.doc,
            &preview,
            &mut self.resolved,
        );
        for gap in self.session.gaps() {
            render::draw_gap(&painter, &self.viewport, &gap);
        }
        if let Some(context_menu::Item::Shape(act)) = self.context_menu.hovered() {
            if let Some(doomed) = self.session.doomed(act, &self.doc) {
                render::draw_doomed(&painter, &self.viewport, &self.doc, doomed, background);
            }
        }
        for gap in self.session.bridged_gaps() {
            render::draw_bridged_gap(&painter, &self.viewport, gap);
        }
        for guide in self.session.guides(self.cursor_model, &self.doc) {
            render::draw_guide(&painter, &self.viewport, &guide);
        }
        // プロパティパネルで値をドラッグしている間の仮の形（Issue #31 段階 2）。図面はまだ変えて
        // いないので、ラバーバンドと同じ経路で描く。
        render::draw_preview(
            &painter,
            &self.viewport,
            &self.doc,
            self.properties_panel.drag_preview(),
            &mut self.resolved,
        );
        // コンポーネントのパネルで値を引いている間の、付いてくる寸法。つまみを引いているときと同じ見せ方。
        if !pulled.is_empty() {
            let posed = pulled.into_iter();
            let posed = || {
                posed
                    .map(|(id, inst)| (id, cad_core::Geometry::Instance(inst)))
                    .collect()
            };
            render::draw_preview(
                &painter,
                &self.viewport,
                &self.doc,
                &self.session.dimensions_to_follow(&self.doc, posed),
                &mut self.resolved,
            );
        }

        // グリップ（Issue #30）。図形と仮の形の上に描く。乗せているものは大きく、掴んでいるものは赤。
        let grips = shown::one_per_group(&self.session.grips(&self.doc, pick_tolerance));
        let hovered = self.hover.hovered_grip();
        let hot = self.session.hot_grips();
        // 辺の途中のグリップは、形を変えて描く。
        let is_square = |g: &Grip| !edge_mark::is_edge(g.handle);
        let squares: Vec<Grip> = grips.iter().filter(|g| is_square(g)).copied().collect();
        render::draw_grips(
            &painter,
            &self.viewport,
            &squares,
            hovered.filter(|h| is_square(&h.representative())),
            if hot.first().is_some_and(is_square) {
                &hot
            } else {
                &[]
            },
        );
        edge_mark::draw(&painter, &self.viewport, &self.doc, &grips, hovered, &hot);
        if let Some(g) = hovered {
            render::draw_grip_label(&painter, &self.viewport, g);
        }

        let polar = tracked.and_then(|t| t.polar);
        if let Some(hit) = &polar {
            render::draw_polar_guide(&painter, &self.viewport, hit);
        }
        // 値は 1 つだけ出す。打ちかけの角度があると、形は打った角度で、極の角度とは違う。
        let about = self.hover.refusal().or(self.hover.note());
        let input_box = self
            .session
            .cmdline
            .floating_box(ui.ctx(), self.viewport.rect());
        let readout = about.map(str::to_owned).or(too_large).or_else(|| {
            let now = ui.ctx().input(|i| i.time);
            self.session.readout_at(self.cursor_model, &self.doc, now)
        });
        let label = if let (Some(text), Some(at)) = (readout, response.hover_pos()) {
            // 吸着した点の右上には、スナップの名前が出る。離れた点なら、カーソルのそばとは重ならない。
            let near = self.snapped.filter(|_| reaching.is_none());
            let named = near.map(|s| self.viewport.model_to_screen(s.point));
            let results = self.hover.entity_preview().into_iter().chain(&outcome);
            let results = results.flat_map(|r| r.added.iter().chain(&r.made));
            let ghosts = preview.iter().chain(results);
            let shapes = render::shape_boxes(&self.viewport, &self.doc, ghosts);
            let shown = render::draw_readout(&painter, at, text, named, input_box, &shapes);
            Some(shown)
        } else {
            let hit = polar.as_ref();
            hit.map(|hit| render::draw_polar_label(&painter, &self.viewport, hit, input_box))
        };
        self.session.cmdline.set_cursor_label(label);

        if let Some(middle) = self.session.middle(self.cursor_model) {
            render::draw_middle(&painter, &self.viewport, middle);
        }
        if let Some((candidate, at)) = &reaching {
            render::draw_snap_reach(&painter, &self.viewport, *at, candidate);
        }
        if let Some(at) = raw_cursor
            .and_then(|raw| self.grid_step(raw))
            .and(self.cursor_model)
        {
            grid::draw_mark(&painter, &self.viewport, at, ui.visuals());
        }
        let is_used = self.session.uses_snapped(&self.doc);
        if let Some(candidate) = self.snapped.as_ref().filter(|_| is_used) {
            render::draw_snap_marker(&painter, &self.viewport, candidate, true);
        }

        if let Some((rect, mode)) = active_drag {
            render::draw_selection_rect(&painter, rect, mode);
        }
        if let Some(start) = self.session.window_start() {
            two_clicks::draw_start(&painter, self.viewport.model_to_screen(start.at));
        }

        self.drop_overlay(ui, &painter, response.rect);

        self.draw_timer.push(started.elapsed());

        if response.dragged_by(egui::PointerButton::Middle) && !self.pan_spent {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        } else if response.contains_pointer() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        }

        // クリックで決まる見る範囲（ZOOM の窓・PAN）。このフレームは今の視点で描き終えてから動かす。
        for action in self.session.take_view_actions() {
            self.apply_view_action(action);
            ui.ctx().request_repaint();
        }
    }

    /// 全体表示を、作図領域の大きさが落ち着くまで続ける。
    ///
    /// 全体表示にした直後は、作図領域の大きさがまだ動くことがある（起動した最初のフレームの仮の大きさ、
    /// 後から効く最大化）。大きさが変わるたびに合わせ直し、[`FIT_SETTLE_SECONDS`] たつか、利用者が
    /// 何か操作したら終わる。
    fn keep_fitting(&mut self, ui: &egui::Ui, canvas: egui::Rect) {
        let Some(mut fit) = self.fitting.take() else {
            return;
        };
        let (now, acted) = ui.input(|i| {
            let acted = i.events.iter().any(|e| {
                matches!(
                    e,
                    egui::Event::Key { pressed: true, .. }
                        | egui::Event::Text(_)
                        | egui::Event::Ime(_)
                        | egui::Event::PointerButton { pressed: true, .. }
                        | egui::Event::MouseWheel { .. }
                        | egui::Event::Zoom(_)
                )
            });
            (i.time, acted)
        });
        // 頼んだフレームの入力（確認の Enter など）は、頼むための操作なので数えない。
        if fit.size.is_some() && acted {
            return;
        }
        if fit.size != Some(canvas.size()) && canvas.width() > 0.0 && canvas.height() > 0.0 {
            let bounds = self.fit_bounds(fit.to);
            self.viewport.zoom_to_fit(bounds, FIT_MARGIN);
            fit.size = Some(canvas.size());
        }
        // 最大化を待っている間は、時間を数え始めない。
        if self.maximize == Maximize::Done {
            let since = *fit.since.get_or_insert(now);
            if now - since >= FIT_SETTLE_SECONDS {
                return;
            }
        }
        self.fitting = Some(fit);
        ui.ctx().request_repaint();
    }

    /// いま押しているボタンを、作図領域の操作に使ってよくないか。真なら離すまで（ドラッグも）使わない。
    ///
    /// - **一覧（ポップアップ）を閉じるのに使った。** egui の `Popup` は外側のクリックを下の部品へも
    ///   通すので、そのままだと一覧を閉じるクリックで点が置かれ、選択が外れ、TRIM が線を切り、右なら
    ///   実行中のコマンドが終わる。特定の一覧ではなく、開いているポップアップすべてに効く
    /// - **押している間にモーダルが出た**（未保存・上書きの確認、保存せずに終わった図面の窓、
    ///   ファイルダイアログ待ち。Issue #139）。egui は離した知らせを押した側へ届けるので、そのままだと、
    ///   窓の裏で点が置かれる。モーダルが閉じてから離したときも同じ
    ///
    /// - **一覧の窓（`F1`）の行を、ダブルクリックした。** 1 回目で窓が閉じ、2 回目は図面の上になる
    ///
    /// 毎フレーム 1 回、作図領域のマウスの操作を見る前に呼ぶ。
    fn press_is_spent(&mut self, response: &egui::Response, ui: &egui::Ui) -> bool {
        use egui::PointerButton::{Middle, Primary, Secondary};
        let modal = self.files.is_modal();
        let (primary, secondary, middle, primary_down, any_down) = ui.input(|i| {
            let p = &i.pointer;
            (
                p.button_pressed(Primary),
                p.button_pressed(Secondary),
                p.button_pressed(Middle),
                p.button_down(Primary),
                p.any_down(),
            )
        });
        // 新しく押した。OS のファイルダイアログの上で離すと、離した知らせは届かないので、押し直しで
        // 始め直す（でないと、ダイアログを閉じた後の最初のクリックが効かない）。左を押したまま右や中を
        // 押したときは、左がまだ使えないボタンのまま。パンは点も選択も変えないので、左とは別に、中を
        // 押し直せば使える（左を離した知らせが届かなくても、次に左を押すまで待たせない）。
        if primary || ((secondary || middle) && !primary_down) {
            self.press_spent = false;
        }
        if middle || !any_down {
            self.pan_spent = false;
        }
        if modal {
            self.press_spent = true;
            self.pan_spent = true;
        }
        if (primary || secondary) && self.popup_was_open && response.contains_pointer() {
            self.press_spent = true;
            // ドラッグでは egui の一覧が閉じないので、ここで閉じる。
            egui::Popup::close_all(ui.ctx());
        }
        if primary && self.help.takes_press(ui.ctx()) {
            self.press_spent = true;
        }
        let spent = self.press_spent;
        if spent {
            // 引きかけの矩形は、離しても選択にしない。
            self.rect_drag = None;
            self.session.drop_window_start();
            self.ignore_release = false;
        }
        if !any_down {
            self.press_spent = false;
        }
        spent
    }

    /// マウス操作を処理し、描画すべき選択矩形があれば返す。
    ///
    /// # クリック判定に `clicked_by()` だけを使わない理由
    ///
    /// egui が押下〜解放を「クリック」と認めるのは、**押した位置から 6.0px 以内**かつ
    /// **押していた時間が 0.8 秒未満**のときだけ
    /// （`egui::InputOptions` の `max_click_dist` / `max_click_duration`）。
    /// どちらかを外れると `Response::clicked_by()` は `false` になり、
    /// egui はその操作をドラッグとして扱う。
    ///
    /// CAD の作図では、狙いを定めてゆっくり押す・押しながら微妙に手が動く、が日常的に起きる。
    /// `clicked_by()` だけで点を拾っていると、そうした操作が**黙って捨てられる**。
    ///
    /// そこで **「キャンバス上で主ボタンが離された」ことを合図にする**。
    /// `drag_stopped_by()` は距離超過でも時間超過でも発火するので、両方の原因を一度に塞げる。
    ///
    /// なお egui 側の閾値（`ctx.options_mut`）を緩める案は採らない。
    /// ダブルクリック判定にも影響し、時間の条件は別途上げる必要があるため。
    ///
    /// 押してから離すまでの動きは `behavior_tests/window_select.rs` で確かめている。実際のマウスの届き方
    /// （1 フレームに重なる量など）までは再現しないので、変更したら手でも確認すること。
    fn handle_pointer(
        &mut self,
        response: &egui::Response,
        ui: &egui::Ui,
    ) -> Option<(egui::Rect, WindowMode)> {
        let shift = ui.input(|i| i.modifiers.shift);
        let pick_tolerance = self.viewport.px_to_model_len(PICK_RADIUS_PX);

        // ---- 右クリック（Issue #116、ADR-0052） ----
        //
        // メニューが開いている間と、メニューを閉じるために押したボタンは、下の点の指定や選択に
        // 渡さない。
        if self.context_menu.blocks_canvas(ui) {
            return None;
        }
        if let Some(pos) = self.context_menu.right_click(response, ui) {
            self.session.drop_window_start();
            self.handle_right_click(pos, shift, pick_tolerance);
            return None;
        }

        // 主ボタンが離されたか。クリックと判定されなかった解放もここで拾う。
        let released = response.clicked_by(egui::PointerButton::Primary)
            || response.drag_stopped_by(egui::PointerButton::Primary);

        // 点の指定には「離した位置」を使う。スナップはその時点のカーソル位置から
        // 計算されているので、離した位置なら**マーカーの出ている点と実際に入る点が一致する**。
        // 押した位置を使うと、スナップ表示と入力結果がずれる。
        let released_pos = response.interact_pointer_pos();

        // このフレームの主ボタンの操作。「押した」から始まるのに前のドラッグが残っていたら、離した知らせが
        // 来ていない（押している間に OS にマウスを奪われたときなど）。そのままだと、次のクリックがその
        // 終わりになって効かないので、捨てて、いま押したぶんから始め直す。
        let events = primary_events(ui);
        if matches!(events[..], [(_, true), ..]) {
            self.rect_drag = None;
            // 作図領域の外（パネルや確認の窓）を押したのなら、離しても何もしない。egui はまだ前の
            // ドラッグの続きと見ていて、外で離した知らせもここへ届ける。
            self.ignore_release = !response.contains_pointer();
            self.leaves_field = !self.session.cmdline.owns_keys();
            let pressed = events.first().map(|(pos, _)| *pos);
            let on_undo = pressed.is_some_and(|pos| self.ribbon.undo_buttons().contains(pos));
            // UNDO のボタンは、囲みだけをやめる（`Session::undo_window_start`）ので、離すまで残しておく。
            if self.ignore_release && !on_undo {
                self.session.drop_window_start();
            }
        }
        // 最初に離した位置。離した後も、同じフレームの中でカーソルは動く。
        let released_at = events.iter().find(|(_, down)| !down).map(|(pos, _)| *pos);

        // なぞっている間に、Esc でやめた・Ctrl+Z で戻したなど。続きは捨てて、離しても何もしない。
        let is_stale = |t: &Trace| !self.session.wants_trace() || !t.is_current(&self.doc);
        if self.trace.as_ref().is_some_and(is_stale) {
            self.ignore_release = self.trace.take().is_some_and(|t| t.is_moving);
        }

        // 押して、動かして、離すまでが 1 フレームに収まった。egui はクリックともドラッグとも言わないので、
        // 生の知らせから拾う。
        let whole = match events[..] {
            [(from, true), (to, false), ..] if !released && !self.ignore_release => {
                Some((from, to))
            }
            _ => None,
        };
        let whole = whole.filter(|(from, _)| {
            response.rect.contains(*from) && ui.ctx().layer_id_at(*from) == Some(response.layer_id)
        });

        // ---- 離しても何もしないドラッグ（グリップの上か、作図領域の外で押した、なぞるのをやめた） ----
        //
        // グリップは、押してドラッグした時点で掴んでいるので、離したときの解放は確定のクリックにしない
        // （確定は次のクリック）。ドラッグの途中で Esc で取り消していても、解放は捨てる
        // （待機中の解放として扱うと、離した位置で選択が変わる）。
        if self.ignore_release {
            if released {
                self.ignore_release = false;
                return None;
            }
            if !response.dragged_by(egui::PointerButton::Primary) {
                // 解放を見届けられなかった（キャンバスの外で離したなど）。次のクリックを捨てない。
                self.ignore_release = false;
            }
        }

        // ---- ダブルクリック（文字の打ち直し・コンポーネントの中身の編集） ----
        let is_double = response.double_clicked_by(egui::PointerButton::Primary);
        if is_double && !self.idle_click && !self.session.has_active_tool() {
            // コマンドの最後のクリックに続けて押した。置いたばかりの図形のグリップを掴むと、次のクリックで
            // 形が変わる。
            self.rect_drag = None;
            return None;
        }
        if self.idle_click && !shift && is_double {
            self.idle_click = false;
            if let Some(pos) = released_pos {
                let at = self.viewport.screen_to_model(pos);
                let picker = self.hover.picker();
                if self
                    .session
                    .edit_double_clicked(at, pick_tolerance, &mut self.doc, picker)
                {
                    self.rect_drag = None;
                    // 断られたときも、1 回目のクリックで始めた囲みは残さない。
                    self.session.drop_window_start();
                    self.drain_session_actions();
                    return None;
                }
            }
        }

        // ---- 点の入力待ち中 ----
        //
        // この状態では矩形選択に入らないので、離されたら常に点として拾ってよい。
        // 距離の閾値は設けない（手が動いていても拾えるようにするのが目的）。
        // 囲んだ図形も受け取る段階（MATCHPROP）は、選択と同じ扱い（下）。
        if self.session.wants_point() && !self.session.wants_window() {
            if self.drag_box(response, ui) || self.drag_trace(response, ui, shift, pick_tolerance) {
                return None;
            }
            // 押している間に（キーで）コマンドが始まった。離しても選択にしない。
            self.rect_drag = None;
            let missed = whole.map(|(_, to)| to);
            if let Some(pos) = released_pos.filter(|_| released).or(missed) {
                self.place_point(pos, shift, pick_tolerance);
            }
            return None;
        }

        // ---- 選択（クリックと、左ドラッグの矩形） ----
        //
        // どちらも**押した位置**で決める。動いた後のカーソルで決めると、押した図形や、囲んだつもりの
        // 図形が外れる（Issue #140）。egui がドラッグとみなすのは 6px を超えて動いたのを見た後の
        // フレームで、速く動かすほど、また 1 フレームが長いほど、カーソルは先へ進んでいる。
        let dragged = response.drag_started_by(egui::PointerButton::Primary);
        let from_press = ui
            .input(|i| i.pointer.press_origin())
            .map(|from| RectDrag { from, shift });
        if dragged && self.rect_drag.is_none() {
            // 前のクリックを離したのと同じフレームに押した。egui はそのフレームでは押していると言わず、
            // コマンドの最後の点なら上で戻っているので、下の `pressed` では覚えられていない。
            if let Some(drag) = from_press {
                self.press_to_select(drag, pick_tolerance);
            }
        }
        if let Some((from, _)) = whole {
            self.press_to_select(RectDrag { from, shift }, pick_tolerance);
        }
        let is_repeated = is_double || response.triple_clicked_by(egui::PointerButton::Primary);
        let starts_window = !is_repeated && !self.leaves_field;
        if let Some(drag) = self.rect_drag {
            let to = released_at.or_else(|| ui.input(|i| i.pointer.interact_pos()));
            // 2 回のクリックの囲みの途中。角を押す手が滑っただけなら、その囲みを続ける。
            let joins = self.session.window_start().is_some();
            let threshold = if joins {
                NEW_WINDOW_PX
            } else {
                DRAG_THRESHOLD_PX
            };
            let window = to.and_then(|to| drag.window(to, threshold));
            if window.is_some() {
                self.session.drop_window_start();
            }
            let joins = joins && window.is_none();
            // egui の `drag_stopped_by` は待たない。左ドラッグの途中で右や中のボタンを押して離すと、
            // 左を離しても来ない。矩形がカーソルに付いたまま残り、次のクリックも効かなくなる。
            let ended = released_at.is_some() || !ui.input(|i| i.pointer.primary_down());

            // グリップの上で押してドラッグしたら、矩形選択にせずにその場で掴む。
            // 作図領域の外で押したドラッグでも始めない（egui は、すぐ外の数 px で押したものも届けてくる）。
            // 動かして離すまでが 1 フレームに収まると、`dragged` にならない。
            if !joins
                && (dragged || (ended && window.is_some()))
                && (self.grab_grip(drag.from, drag.shift, pick_tolerance)
                    || !response.rect.contains(drag.from))
            {
                self.rect_drag = None;
                self.ignore_release = !ended;
                return None;
            }
            if !ended {
                return window;
            }

            self.rect_drag = None;
            if let Some((rect, mode)) = window {
                let model_rect = Aabb::new(
                    self.viewport.screen_to_model(rect.min),
                    self.viewport.screen_to_model(rect.max),
                );
                self.session
                    .handle_rect_select(model_rect, mode, drag.shift, &mut self.doc);
            } else {
                self.pick_or_corner(drag, to.unwrap_or(drag.from), pick_tolerance, starts_window);
            }
        } else if released {
            // 押して離すまでが 1 フレームに収まったクリックなど。
            if let Some(from) = released_at.or(released_pos) {
                let drag = RectDrag { from, shift };
                self.pick_or_corner(drag, from, pick_tolerance, starts_window);
            }
        }

        let pressed = response.is_pointer_button_down_on()
            && ui.input(|i| i.pointer.button_pressed(egui::PointerButton::Primary));
        if let Some(drag) = from_press.filter(|_| pressed) {
            self.press_to_select(drag, pick_tolerance);
        }
        None
    }

    /// 作図領域の右クリック。**確定するものがあれば `Enter`、何も無ければメニュー**（ADR-0052）。
    ///
    /// 確定するもの = 実行中のコマンド（選択待ち・グリップを掴んでいる間を含む）か、入力欄の
    /// 打ちかけの文字。
    ///
    /// 点を聞かれている間の `Shift`+右クリックだけは、次の 1 点の決め方のメニュー（ADR-0055）。
    fn handle_right_click(&mut self, pos: egui::Pos2, shift: bool, pick_tolerance: f64) {
        // 変換中は確定もメニューも出さない（ADR-0002）。モーダルは作図領域を覆うが、押している間に
        // 出ると、離したときのクリックは押した側（作図領域）に届くので、ここでも見る。
        if self.session.is_composing() || self.files.is_modal() {
            return;
        }
        if self.session.text_entry().is_some() {
            self.session.finish_typing(&mut self.doc);
            return;
        }
        if shift && self.session.wants_snap() {
            self.context_menu.open_aim(pos, &self.session.choices());
            return;
        }
        // ふつうの右クリック（`Enter`）にすると、コマンドが終わる。
        if shift && self.session.refuse_aim_menu() {
            return;
        }
        if self.session.has_active_tool() || self.session.cmdline.has_input() {
            self.session.cmdline.press_enter();
            // 動的入力がオンなら、入力欄を描いた後（`dynamic_input_area`）に確定する。
            // オフのときは画面下の入力欄をもう描き終えているので、ここで確定する。
            if !self.session.cmdline.frame_is_dynamic() {
                let submission = self.session.cmdline.finish_frame();
                self.apply_submission(submission);
            }
            return;
        }
        let model = self.viewport.screen_to_model(pos);
        self.session
            .select_for_menu(model, pick_tolerance, &self.doc, self.hover.picker());
        self.context_menu.open(pos);
    }

    /// 右クリックのメニューを描き、選ばれた項目を実行する。
    ///
    /// どの項目も、同じことをするキー・ボタンと同じ経路を通す（結果も履歴の行も同じになる）。
    fn context_menu_area(&mut self, ctx: &egui::Context) {
        use context_menu::Item;

        if !self.context_menu.is_open() {
            return;
        }
        let targets = self.session.menu_layers(&self.doc);
        let is_locked = |id| self.doc.layers().get(id).is_some_and(|l| l.locked);
        let history = self.doc.history();
        let choices = self.session.choices();
        let now = context_menu::Situation {
            choices: &choices,
            layer_count: targets.len(),
            is_away: self.session.menu_is_away(),
            on_locked: targets.iter().any(|id| is_locked(*id)),
            can_make_current: targets.len() == 1 && !targets.contains(&self.doc.layers().current()),
            layers: if self.session.can_restore_layers(&self.doc) {
                context_menu::LayersShown::Isolated
            } else if hidden_count(&self.doc) > 0 {
                context_menu::LayersShown::SomeHidden
            } else {
                context_menu::LayersShown::All
            },
            last_command: self.session.cmdline.last_command(),
            can_undo: history.can_undo() || self.session.can_restore_discarded(&self.doc),
            can_redo: history.can_redo(),
            has_selection: !self.session.selection.is_empty(),
            has_base: self.session.last_point().is_some(),
            lacks_tangent: self.session.lacks_tangent(),
            path: self.session.path_menu(&self.doc),
            can_join: self.session.can_join_selection(&self.doc),
        };
        let Some(item) = self.context_menu.show(ctx, &now) else {
            return;
        };
        self.leave_parameter(ctx);
        match item {
            Item::Repeat => self.apply_submission(Submission::Empty),
            Item::Deselect => self.apply_submission(Submission::Cancel),
            Item::Key(key) => {
                self.session.handle_drawing_key(key, &mut self.doc);
                self.drain_session_actions();
            }
            Item::Command(name) => {
                self.session.start_command_from_ui(name, &mut self.doc);
                self.drain_session_actions();
            }
            Item::ZoomAll => self.apply_view_action(ViewAction::ZoomAll),
            Item::Properties => self.toggle_panel(Part::Properties),
            Item::Layer(act) => {
                self.session.menu_layer_act(act, &mut self.doc);
                self.drain_session_actions();
            }
            Item::Aim(choice) => self.session.aim_from_ui(choice),
            Item::Choice(i) => self.press_choice(&choices[i].act),
            Item::Shape(act) => {
                self.session.menu_shape_act(act, &mut self.doc);
                self.drain_session_actions();
            }
        }
        // 図面とパネルはもう描き終えているので、結果は次のフレームに出る。
        ctx.request_repaint();
    }

    /// コマンドとキーの一覧を描き、選ばれたコマンドを始める（リボンのボタンと同じ扱い）。
    fn help_area(&mut self, ctx: &egui::Context) {
        let opens = std::mem::take(&mut self.opens_help);
        if self.session.text_entry().is_some() {
            // 文字の欄と重なり、`Esc` がどちらのものか分からなくなる。
            self.help.close(ctx);
            if opens {
                self.session.cmdline.info(
                    "文字を打っている間は一覧を開けません。文字を置くか、Esc でやめてから開いてください",
                );
            }
            return;
        }
        if opens {
            self.help.open(ctx);
        }
        let active = self.session.active_command();
        let canvas = self.viewport.rect();
        match self.help.show(ctx, canvas, active, self.files.is_modal()) {
            None => return,
            Some(Chosen::Command(name)) => {
                self.leave_parameter(ctx);
                self.session.start_command_from_ui(name, &mut self.doc);
                self.drain_session_actions();
            }
            Some(Chosen::Switch(key)) => self.press_switch(key),
        }
        ctx.request_repaint();
    }

    /// `pressed`（押した位置）がグリップの上なら掴んで `true`。クリックと同じ `Session::click_target` で
    /// 決める。
    fn grab_grip(&mut self, pressed: egui::Pos2, shift: bool, pick_tolerance: f64) -> bool {
        let model = self.viewport.screen_to_model(pressed);
        let target =
            self.session
                .click_target(model, pick_tolerance, shift, &self.doc, self.hover.picker());
        let ClickTarget::Grip(grip) = target else {
            return false;
        };
        self.session.start_grip(&grip, &self.doc);
        self.session.is_gripping()
    }

    /// 枠の対角をドラッグで決める段階（文字の折り返しの幅）。押した所を 1 つ目の角にする。
    /// 2 つ目の角は、クリックの点と同じく離した所。始めたら `true`。
    fn drag_box(&mut self, response: &egui::Response, ui: &egui::Ui) -> bool {
        if response.is_pointer_button_down_on()
            && ui.input(|i| i.pointer.button_pressed(egui::PointerButton::Primary))
        {
            let pos = ui.input(|i| i.pointer.interact_pos());
            self.box_from = pos.map(|p| self.track(self.viewport.screen_to_model(p)).point);
        }
        if !ui.input(|i| i.pointer.primary_down())
            && !response.drag_stopped_by(egui::PointerButton::Primary)
        {
            self.box_from = None;
        }
        let Some((from, to)) = self.box_from.zip(ui.input(|i| i.pointer.interact_pos())) else {
            return false;
        };
        // クリックのときの手の揺れや、押したまま止まっているだけでは、枠にしない。
        let to = self.viewport.screen_to_model(to);
        let threshold = self.viewport.px_to_model_len(DRAG_THRESHOLD_PX);
        let width = self.session.box_width(from, to, &self.doc);
        if width.is_none_or(|w| w <= threshold) {
            return false;
        }
        self.box_from = None;
        self.session.start_box(from, &self.doc);
        // 動かして離すまでが 1 フレームに収まっていれば、離した所も続けて渡す。
        !response.drag_stopped_by(egui::PointerButton::Primary)
    }

    /// 左ドラッグで、図形を横切ってなぞる段階（TRIM / EXTEND）。
    ///
    /// なぞっている間と、なぞり終えたフレームで `true`。まだクリックの範囲なら `false` で、離すとふつうの
    /// クリックになる。図形の上を押しても始められる。混んだ所には、図形から離れて押せる所が無い。
    /// 押した図形は、横切らなくても含める。線の真上を押すと、横切ったかが計算の誤差で決まってしまう。
    fn drag_trace(
        &mut self,
        response: &egui::Response,
        ui: &egui::Ui,
        shift: bool,
        pick_tolerance: f64,
    ) -> bool {
        let events = ui.input(|i| i.events.clone());
        for event in &events {
            match event {
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    ..
                } if response.contains_pointer() && self.may_trace(*pos) => {
                    let from = self.viewport.screen_to_model(*pos);
                    let picker = self.hover.picker();
                    let pressed =
                        self.session
                            .click_target(from, pick_tolerance, shift, &self.doc, picker);
                    let pressed = match pressed {
                        ClickTarget::Entity { id, at } => Some((id, vec![at])),
                        _ => None,
                    };
                    self.trace = Some(Trace::new(&self.doc, from, pressed));
                }
                egui::Event::PointerMoved(pos) => self.trace_to(*pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    ..
                } => {
                    self.trace_to(*pos);
                    let Some(trace) = self.trace.take().filter(|t| t.is_moving) else {
                        return false;
                    };
                    self.session
                        .handle_trace(trace.finish(), shift, &mut self.doc);
                    return true;
                }
                _ => {}
            }
        }
        if !ui.input(|i| i.pointer.primary_down()) {
            // 離した知らせが来なかった（押している間に OS にマウスを奪われたときなど）。
            self.trace = None;
        }
        self.trace.as_ref().is_some_and(|t| t.is_moving)
    }

    /// `pos` を押したら、なぞり始めるか。
    fn may_trace(&self, pos: egui::Pos2) -> bool {
        self.session.wants_trace() && self.viewport.rect().contains(pos)
    }

    /// なぞっているポインタが `pos` へ動いた。
    fn trace_to(&mut self, pos: egui::Pos2) {
        let Some(trace) = &mut self.trace else {
            return;
        };
        let from = self.viewport.model_to_screen(trace.path()[0]);
        if !trace.is_moving && from.distance(pos) <= DRAG_THRESHOLD_PX {
            return;
        }
        trace.is_moving = true;
        let picker = self.hover.picker();
        let to = self.viewport.screen_to_model(pos);
        trace.move_to(&self.doc, to, |a, b| picker.along(&self.doc, a, b));
    }

    /// スクリーン座標を入力点として `Session` へ渡す。
    fn place_point(&mut self, pos: egui::Pos2, shift: bool, pick_tolerance: f64) {
        // 直している文字の外のクリックは、確定するだけ。続けてもう一度押せば、ダブルクリックになる。
        let is_editing = |e: &TextEntry| e.target().is_some();
        self.idle_click =
            !self.session.has_active_tool() || self.session.text_entry().is_some_and(is_editing);
        if self.snapped.is_none() {
            let on_shape = || {
                let at = self.viewport.screen_to_model(pos);
                self.snap.points_at_shape(&self.doc, at, &self.viewport)
            };
            if let Some(refusal) = self.session.unsnapped_refusal(on_shape) {
                self.session.cmdline.error(refusal);
                return;
            }
        }
        // 吸着していればその点を使う。クリック位置そのままではなく
        // スナップ点が入力されるのが OSNAP の要点。吸着していなければ直交・極をかける。
        // ラバーバンド（`canvas`）と同じ `track` を通すので、見えている線の先と一致する。
        let raw = self.viewport.screen_to_model(pos);
        self.session.set_unsnapped(Some(raw));
        let model = self.track(raw).point;
        let step = self.grid_step(raw);
        // 寸法入力で固定した値（錠前）をかける。ラバーバンド（`canvas`）と同じ計算を通すので、
        // 見えている線の先とクリックで入る点が一致する。固定値から点が決まらない位置
        // （角度だけ固定してその反対側など）では、`Enter` と同じく点を入れずにエラーにする。
        let is_same = |p: Point2| {
            let base = self.session.dimension_base();
            base.or(self.session.length_from(p))
                .is_some_and(|b| b.eq_tol(p))
        };
        let is_flat = is_same(model) && !self.session.has_set_size();
        if step.is_some() && !self.session.is_gripping() && is_flat {
            // 目より小さく動かしただけで、同じ点になる。長さ 0 と断られても、理由が分からない。
            self.session.cmdline.error(
                "グリッドの同じ目です。もっと離すか、拡大してください（F9 で吸い付きを切れます）",
            );
            return;
        }
        match self.session.constrain(model) {
            // ホバーの強調と同じ索引で拾う（`Session::click_target` を通る）。
            Ok(model) => self.session.handle_click(
                model,
                shift,
                pick_tolerance,
                &mut self.doc,
                self.hover.picker(),
            ),
            Err(e) => {
                let why = self.session.dimension_kind().explain(e);
                self.session.cmdline.error(why);
            }
        }
        self.snap.release();
    }
}

/// `shortcut` を押したか。押し続けたときの繰り返しは捨てる（開いて閉じてを繰り返して、点滅する）。
fn pressed_once(ui: &egui::Ui, shortcut: &egui::KeyboardShortcut) -> bool {
    ui.input_mut(|i| {
        let is_first = i.events.iter().any(|e| {
            matches!(e, egui::Event::Key { key, pressed: true, repeat: false, .. }
                if *key == shortcut.logical_key)
        });
        i.consume_shortcut(shortcut) && is_first
    })
}

/// このフレームに、キーか文字が打たれたか。
fn has_typed(i: &egui::InputState) -> bool {
    i.events.iter().any(|e| {
        matches!(
            e,
            egui::Event::Text(_) | egui::Event::Key { pressed: true, .. }
        )
    })
}

impl CadApp {
    /// ステータスバーの切り替え部品（OSNAP / ORTHO / POLAR / DYN / HINT）。
    ///
    /// 座標の直後に置く。幅が足りないとステータスバーは右端から切れるので、
    /// クリックで操作する部品を情報表示より先にする（Issue #38。PR #35 で ORTHO / POLAR が
    /// 増え、幅 800px で DYN が画面外になってクリックできなかった）。
    ///
    /// 戻り値は区切り線 1 本ぶんの幅（線と前後の間隔）。後ろの情報表示が入り切るかの判定に使う。
    fn status_toggles(&mut self, ui: &mut egui::Ui) -> f32 {
        let usual_gap = ui.spacing().item_spacing.x;
        if status_toggle::is_narrow(ui) {
            ui.spacing_mut().item_spacing.x = status_toggle::NARROW_GAP;
        }
        // `OSNAP` は吸着中に `OSNAP:最近点` のように伸びる。欄の幅をいちばん長い表示で
        // 固定し、後ろの部品の押す位置が吸着のたびに動かないようにする（PR #39）。
        let snapped = |kind| match kind {
            // 3 文字までにする。幅 800px で、レイヤと 3 桁の選択の数を押し出さないため。
            SnapKind::Quadrant => "OSNAP:四半円".to_owned(),
            _ => format!("OSNAP:{}", kind.label()),
        };
        let osnap_width = SnapKind::all()
            .into_iter()
            .map(|k| text_width(ui, &snapped(k)))
            .fold(text_width(ui, "OSNAP"), f32::max);
        let status = self.snap.status();
        // 吸着中はその種別を出す。マーカーの形と合わせて確認できるように。種類を絞っていれば、オフの
        // 間も吸着する。
        let (label, is_lit) = match (self.snap.held(), status) {
            (Some(c), _) => (snapped(c.kind), true),
            (None, SnapStatus::On) => ("OSNAP".to_owned(), true),
            // 全体はオンでも吸い付かないので、色だけ消す。
            (None, SnapStatus::NoKinds) => ("OSNAP".to_owned(), false),
            (None, SnapStatus::Off) => ("osnap".to_owned(), false),
        };
        let osnap_text = egui::RichText::new(label).monospace().color(if is_lit {
            render::ON_COLOR
        } else {
            ui.visuals().weak_text_color()
        });
        let mut osnap_tip = format!(
            "オブジェクトスナップの ON/OFF  {}（点を指定するときに効く）\n\
             右クリックか ▼ で種類を選ぶ\n\
             点を聞かれている間は、作図領域の Shift + 右クリックで次の 1 点だけ種類を選べる",
            shortcuts::label(&shortcuts::OSNAP)
        );
        if status == SnapStatus::NoKinds {
            osnap_tip.insert_str(0, "種類がすべてオフなので、吸い付きません\n");
        }
        // ▼ は間を空けずに続け、`OSNAP` に付いた部品に見せる。
        let (osnap_label, more) = fixed_width(ui, osnap_width + snap_list::BUTTON_WIDTH, |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let label = fixed_width(ui, osnap_width, |ui| {
                status_toggle::show(ui, osnap_text).on_hover_text(osnap_tip)
            });
            (label, snap_list::button(ui))
        });
        if osnap_label.clicked() {
            self.toggle_osnap();
        }
        let toggle = if osnap_label.secondary_clicked() {
            Some(snap_list::Toggle::Open)
        } else {
            more.clicked().then_some(snap_list::Toggle::Flip)
        };
        let chosen = snap_list::show(&more, toggle, self.snap.modes(), status);
        if let Some(modes) = chosen {
            self.snap.set_modes(modes);
        }
        status_toggle::separator(ui);
        if let Some(mode) = drafting::status_toggles(ui, self.drafting, self.shift_flip_active()) {
            self.toggle_drafting(mode);
        }
        // 動的入力。OSNAP と同じ見せ方にし、クリックでも切り替えられるようにする。
        let dyn_text = if self.session.cmdline.is_dynamic() {
            egui::RichText::new("DYN")
                .monospace()
                .color(render::ON_COLOR)
        } else {
            egui::RichText::new("dyn")
                .monospace()
                .color(ui.visuals().weak_text_color())
        };
        let dyn_label = status_toggle::show(ui, dyn_text).on_hover_text(format!(
            "動的入力（カーソル横の入力欄）の ON/OFF  {}",
            shortcuts::label(&shortcuts::DYNAMIC_INPUT)
        ));
        if dyn_label.clicked() {
            self.toggle_dynamic_input();
        }
        // HINT は動的入力のそばに出るもので、DYN がオンのときだけ効く。DYN の続きとして
        // 区切り線を挟まずに並べる（幅を節約し、DYN に付いた切り替えに見えるように）。
        self.hint_toggle(ui);
        if let Some(switch) = grid::status_toggles(ui, self.grid, &self.viewport) {
            self.toggle_grid(switch);
        }
        ui.spacing_mut().item_spacing.x = usual_gap;
        // 区切り線の幅はスタイルで決まるので、実際に描いた前後の位置から測る。
        let before = ui.cursor().min.x;
        ui.separator();
        ui.cursor().min.x - before
    }

    /// ステータスバーの「実行中」と、コンポーネントの「「扉」を編集中」。「編集中」のほうがクリックされたら
    /// `true`（編集を終える）。
    ///
    /// 「実行中」の欄は待機中も空のまま幅を確保する。出たり消えたりするたびに後ろの表示が
    /// 跳ねないように（PR #39）。文字は「実行中」だけにする（もとは「コマンド実行中」）。HINT が
    /// 増えても、幅 800px でレイヤと選択の表示を押し出さないため（Issue #27、ADR-0048 決定 6）。
    /// 何の実行中かは琥珀色・カーソル横のプロンプト・リボンのボタンの色で分かり、ツールチップでも補う。
    ///
    /// 「編集中」は、編集に入ってから終えるまで出し続ける（Issue #140、ADR-0033 の追記）。レイヤ（`layer`）と
    /// 選択を押し出してしまう幅では名前を省き、「実行中」の欄に「編集中」とだけ出す。その欄は「実行中」より
    /// 優先する（編集中かどうかは、ほかに見分ける所が無い）。
    fn status_modes(&self, ui: &mut egui::Ui, separator_width: f32, layer: &str) -> bool {
        const RUNNING: &str = "実行中";
        const RUNNING_TIP: &str = "コマンドの実行中（Esc で中断）";
        let running = self.session.has_active_tool();
        let running_width = text_width(ui, RUNNING);

        let name = self.session.editing().map(|e| e.component(&self.doc));
        let named = name
            .map(|name| format!("「{}」を編集中", ellipsize(name, STATUS_NAME_MAX_CHARS)))
            .filter(|named| {
                // 選択の数は 3 桁ぶん見ておく。1 つ選ぶたびに出し方が変わらないように。
                let texts = [named, layer, "選択 000"].map(|t| text_width(ui, t) + separator_width);
                running_width + texts.iter().sum::<f32>() <= ui.available_width()
            });
        let editing_label = |ui: &mut egui::Ui, name: &str, text: &str, more: &str| {
            let tip = format!(
                "コンポーネント「{name}」を編集中\nクリックするか、{EXIT_COMMAND}（BC）で終える{more}"
            );
            ui.add(mode_label(text).sense(egui::Sense::click()))
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(tip)
                .clicked()
        };

        let mut end_edit = false;
        fixed_width(ui, running_width, |ui| match (name, &named) {
            (Some(name), None) => {
                let more = running.then(|| format!("\n{RUNNING_TIP}"));
                end_edit = editing_label(ui, name, "編集中", &more.unwrap_or_default());
            }
            _ if running => {
                ui.add(mode_label(RUNNING)).on_hover_text(RUNNING_TIP);
            }
            _ => {}
        });
        ui.separator();
        if let (Some(name), Some(named)) = (name, named) {
            end_edit = editing_label(ui, name, &named, "");
            ui.separator();
        }
        end_edit
    }
}

/// ステータスバーの「実行中」「編集中」の文字（琥珀色）。
fn mode_label(text: &str) -> egui::Label {
    egui::Label::new(egui::RichText::new(text).monospace().color(MODE_COLOR)).selectable(false)
}

/// ステータスバーで、いつもと違う状態に付ける琥珀色。
const MODE_COLOR: egui::Color32 = egui::Color32::from_rgb(0xff, 0xc1, 0x07);

/// このフレームの主ボタンの操作を、起きた順に。位置と、押したか（`false` は離した）。
fn primary_events(ui: &egui::Ui) -> Vec<(egui::Pos2, bool)> {
    let primary = |event: &egui::Event| match event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            ..
        } => Some((*pos, *pressed)),
        _ => None,
    };
    ui.input(|i| i.events.iter().filter_map(primary).collect())
}

/// 等幅の文字列の幅 [px]。
pub(crate) fn text_width(ui: &egui::Ui, text: &str) -> f32 {
    ui.painter()
        .layout_no_wrap(
            text.to_owned(),
            egui::TextStyle::Monospace.resolve(ui.style()),
            egui::Color32::PLACEHOLDER,
        )
        .size()
        .x
}

/// 幅を `width` に固定した欄に中身を描く（中身が短くても幅を確保する）。
fn fixed_width<R>(ui: &mut egui::Ui, width: f32, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.allocate_ui_with_layout(
        egui::vec2(width, ui.spacing().interact_size.y),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_min_width(width);
            add(ui)
        },
    )
    .inner
}

/// 情報表示を前から順に、区切り線つきで横に並べる。入り切らない項目に来たら、
/// その項目から後ろを区切り線ごと省く（文字の途中で切らない。後ろの短い項目も出さない）。
///
/// `separator_width` は区切り線 1 本ぶんの幅。先頭の項目の前の区切り線は描き済みとする。
///
/// 押せる項目があれば、その応答を返す。
fn show_while_fits(
    ui: &mut egui::Ui,
    items: Vec<InfoItem>,
    separator_width: f32,
) -> Option<egui::Response> {
    let mut button = None;
    for (i, item) in items.into_iter().enumerate() {
        let separator = if i == 0 { 0.0 } else { separator_width };
        if text_width(ui, &item.text) + separator > ui.available_width() {
            return button;
        }
        if i > 0 {
            ui.separator();
        }
        let rich = egui::RichText::new(item.text).monospace();
        let rich = match item.color {
            Some(c) => rich.color(c),
            None => rich,
        };
        // 文字を選ばせない。乗せても I ビームにならないようにする（Issue #41）。
        let label = egui::Label::new(rich).selectable(false);
        let mut response = if item.is_button {
            ui.add(label.sense(egui::Sense::CLICK))
                .on_hover_cursor(egui::CursorIcon::PointingHand)
        } else {
            ui.add(label)
        };
        if let Some(tip) = item.tooltip {
            response = response.on_hover_text(tip);
        }
        if item.is_button {
            button = Some(response);
        }
    }
    button
}

/// ステータスバーの情報表示の 1 項目。
struct InfoItem {
    text: String,
    color: Option<egui::Color32>,
    /// 省略したときの全文など。
    tooltip: Option<String>,
    /// 押せるか。
    is_button: bool,
}

impl InfoItem {
    fn new(text: String) -> Self {
        Self {
            text,
            color: None,
            tooltip: None,
            is_button: false,
        }
    }
}

/// 有効数字がおよそ 3 桁の数。100 以上は整数で出す。
fn rounded(value: f64) -> String {
    let digits = match value {
        v if v >= 100.0 => 0,
        v if v >= 10.0 => 1,
        v if v >= 1.0 => 2,
        _ => 4,
    };
    format!("{value:.digits$}")
}

/// 座標の欄の最小の文字数（`-999999.9999` が入る）。
const COORD_MIN_WIDTH: usize = 12;

/// 座標の欄の文字数。`prev` より狭くはしない。
///
/// 欄の幅が座標の桁で伸び縮みすると、±999999.9999 の境をまたぐたびに後ろの切り替え部品が
/// 約 78px 跳ねる（PR #39 の操作レビュー）。一度広がったら、図面を入れ替えるまで縮めない。
fn coord_width_for(prev: usize, cursor: Option<Point2>) -> usize {
    cursor.map_or(prev, |p| {
        prev.max(fmt_num(p.x).len()).max(fmt_num(p.y).len())
    })
}

/// ステータスバーに出す名前（レイヤ・編集中のコンポーネント）の最大の文字数（省略記号を含む）。
const STATUS_NAME_MAX_CHARS: usize = 16;

/// `max_chars` 文字を超えたら、末尾を「…」にして `max_chars` 文字に収める。
pub(crate) fn ellipsize(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let mut short: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    short.push('…');
    short
}

impl CadApp {
    /// 図面が丸ごと入れ替わった（NEW / OPEN）ので、前の図面に結びついた状態をすべて捨てる。
    ///
    /// **`Document::revision()` は同じ図面の中でしか比べられない。** 読み込んだ図面の版番号は
    /// コマンドの適用回数で決まり中身によらないので、別の図面どうしで一致しうる。版番号だけを
    /// キーにした派生データ（スナップ・ピックの索引、インスタンスの展開結果、プロパティの要約、
    /// 境界の列）や、前の図面の ID を持つ状態（実行中のツール・選択・パネルの編集中）は、
    /// 入れ替えのたびにここで捨てる（Issue #65、PR #63 の B1）。
    ///
    /// **`CadApp` のフィールドを足したら、ここで必ず扱いを決める。** 下の分解は `..` を使わず
    /// 全フィールドを並べているので、足しただけではコンパイルが通らない。図面に結びつくなら捨てる処理を
    /// 書き、図面によらない（見え方・設定・ファイル操作）なら `_` と理由で残す。
    fn drop_derived_state(&mut self) {
        let Self {
            // 図面そのものは呼び出し側が入れ替え済み。
            doc: _,
            // 視点はここでは動かさない。開いたときの全体表示は `fitting` で行う。
            viewport: _,
            // 開いたときに、前の図面で見ていた所を覚えてある。戻れば同じ座標の所を見られる。
            views: _,
            session,
            snap,
            // 直交・極トラッキングとグリッドは利用者の設定。
            drafting: _,
            grid: _,
            // 毎フレームの頭で決め直す。
            shift_flip: _,
            resolved,
            layer_panel,
            component_panel,
            properties_panel,
            side,
            ribbon: _,
            // 元のファイルの控えは、図面を入れ替えるときに `FileOps` が付け替える。
            files: _,
            // ファイルの一覧で、図面の ID を持たない。
            recent: _,
            // 利用者の設定とウィンドウで、図面の ID を持たない。
            settings_store: _,
            autosave,
            hidden_since: _,
            window: _,
            // 次のフレームで、新しい図面のものと比べて付け替える。
            title: _,
            quitting: _,
            snapped,
            hover,
            rect_drag,
            leaves_field,
            ignore_release,
            // ポインタの操作の状態で、図面の ID を持たない。
            is_value_held: _,
            popup_was_open: _,
            press_spent: _,
            pan_spent: _,
            context_menu,
            // クリップボードの中身で、図面の ID を持たない。
            incoming: _,
            // 打っている文字は `session` が持つ。入力欄は、それが無くなれば次のフレームで閉じる。
            text_editor: _,
            // コマンドとキーの一覧で、図面の ID を持たない。
            help: _,
            opens_help: _,
            hatch_bar: _,
            box_from,
            trace,
            idle_click,
            typed_at,
            // 次のフレームのポインタ位置で上書きされる。
            cursor_model: _,
            rest_at: _,
            font_status: _,
            draw_timer: _,
            frame_stats: _,
            initialized: _,
            fitting,
            // ウィンドウの状態で、図面の ID を持たない。
            maximize: _,
            coord_width,
        } = self;
        // 前の図面の中身に合わせた高さを残さない（利用者が決めた高さは別に覚えている）。
        for part in Part::ALL {
            side.forget_content(part);
        }
        // 実行中のツール・選択・コンポーネントの編集・レイヤ名を出した案内（ADR-0039）。
        session.document_replaced();
        // スナップの索引と掴んでいた点。ON/OFF と種別の設定は残す。
        snap.document_replaced();
        *snapped = None;
        // インスタンスの展開結果（版番号が重なると前の図面の定義で描かれる）。
        resolved.document_replaced();
        // ピック用の索引・ホバーの結果・結果プレビューの境界の列（PR #63 のレビュー B1）。
        *hover = Hover::sharing(snap.nearby().clone());
        // 改名中・色見本表示中のレイヤ ID。
        layer_panel.document_replaced();
        // 選択の要約と、編集中の値（打ちかけ・ドラッグ中）と理由。どちらも版番号に結び付けているが、
        // 版番号は新しい図面と重なりうる。残すと、古い要約が出たり、前の図面で打ちかけた値が、新しい
        // 図面の同じ番号の図形へ確定されたりしうる。
        properties_panel.invalidate();
        // 定義の一覧（版番号をキーに使い回す）と、パラメータの打ちかけの値・引いている値・理由（配置の ID を持つ）。
        // 開閉と新しいパラメータ名の下書きは残す。
        component_panel.document_replaced();
        *rect_drag = None;
        *leaves_field = false;
        // 前の図面のグリップを掴んだドラッグ（`document_replaced` がグリップを取り消している）。
        *ignore_release = false;
        // 前に開いた図面の全体表示が残っていても、入れ替えた後（NEW）には掛けない。
        *fitting = None;
        // 前の図面の選択・取り消しの履歴に対して開いたメニュー。
        context_menu.reset();
        // 前の図面で押したボタン。
        *box_from = None;
        *trace = None;
        *idle_click = false;
        *typed_at = None;
        // 座標の欄も最小の幅へ戻す（広がったままにしない）。
        *coord_width = COORD_MIN_WIDTH;
        // 前の図面の自動保存。入れ替わるのは、保存したか、保存しないと利用者が決めた後だけ。
        autosave.discard();
    }

    /// パスを指定して開く（起動時の引数・ドロップ・最近使ったファイル）。
    ///
    /// ダイアログの「開く」と同じ経路を通る。未保存の変更があれば確認を挟む。
    pub fn open_path(&mut self, path: &std::path::Path) {
        self.request_file(PendingAction::OpenPath(path.to_path_buf()));
    }

    /// ファイル操作を頼む唯一の入り口（打つ・リボン・ショートカット・ドロップ・▾・引数）。
    ///
    /// 日本語の変換中は、図面を開く操作と新規を断る。図面が入れ替わると入力欄だけが空になり、
    /// 「変換中」が残って Enter も Esc も効かなくなる（ADR-0002）。
    fn request_file(&mut self, request: PendingAction) {
        let leaves = match &request {
            PendingAction::Run(action) => action.discards_document(),
            PendingAction::OpenPath(_) => true,
        };
        let quits = matches!(request, PendingAction::Run(FileAction::Quit));
        if leaves && !quits && self.session.is_composing() {
            self.session
                .cmdline
                .error("変換中です。確定するか Esc で取り消してから開いてください");
            return;
        }
        if !quits && self.properties_panel.is_composing() {
            self.session
                .cmdline
                .error("変換中です。確定するか Esc で取り消してからもう一度");
            return;
        }
        self.finish_panel_content();
        if quits {
            self.session.adopt_preedit();
        }
        let is_saving = !leaves && self.session.text_entry().is_some();
        if is_saving && self.session.is_composing() {
            let next = match request {
                PendingAction::Run(FileAction::Print) => "印刷してください",
                PendingAction::Run(FileAction::Export) => "書き出してください",
                _ => "保存してください",
            };
            let why = format!("変換中です。確定するか Esc で取り消してから{next}");
            self.session.cmdline.error(why);
            return;
        }
        if self.session.refuse_unplaceable() {
            return;
        }
        if is_saving {
            // 保存はコマンドを中断しないので、打っている文字は、先に置かないとファイルに入らない。
            self.session.place_typed(&mut self.doc);
        }
        if leaves {
            self.session.keep_drawn(&mut self.doc);
        }
        let outcome = match request {
            PendingAction::Run(FileAction::Print | FileAction::Export)
                if self.files.print().is_picking() =>
            {
                // 範囲を選んでいる途中の Ctrl+P は、選ぶのをやめて印刷の窓へ戻る。
                self.session.cancel();
                let view = self.viewport.visible_model_rect();
                self.files.print().picked(None, view);
                return;
            }
            PendingAction::Run(action @ (FileAction::Print | FileAction::Export)) => {
                let purpose = if action == FileAction::Export {
                    Purpose::Export
                } else {
                    Purpose::Print
                };
                let view = self.viewport.visible_model_rect();
                let can_pick = !self.session.has_active_tool();
                self.files.open_print(purpose, &self.doc, view, can_pick)
            }
            PendingAction::Run(action) => {
                let editing = self.session.editing();
                self.files.request(action, &mut self.doc, editing)
            }
            PendingAction::OpenPath(path) => {
                let editing = self.session.editing();
                self.files.request_open_path(&path, &mut self.doc, editing)
            }
        };
        self.report_file_outcome(outcome);
    }

    /// 最近使ったファイルから開く。無くなっていたら一覧から外す。
    fn open_recent(&mut self, path: &std::path::Path) {
        let missing =
            std::fs::metadata(path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
        if !missing {
            self.open_path(path);
            return;
        }
        self.session.cmdline.error(format!(
            "見つかりません: {}（最近使ったファイルの一覧から外しました）",
            path.display()
        ));
        if let Some(note) = self.recent.remove(path) {
            self.session.cmdline.info(note);
        }
    }

    /// 済んだファイル操作の案内をコマンドラインへ出す。
    fn tell(&mut self, notice: Notice) {
        let Notice { done, warning, fix } = notice;
        self.session.cmdline.info(done);
        if let Some(warning) = warning {
            let fix = fix.map_or_else(String::new, |fix| format!("\n  {fix}"));
            self.session.cmdline.warn(warning + &fix);
        }
    }

    /// ファイル操作の結果をコマンドラインへ出す。
    fn report_file_outcome(&mut self, outcome: FileOutcome) {
        for note in self.files.take_notes() {
            self.tell(note);
        }
        match outcome {
            FileOutcome::Nothing => {}
            // 保存。図面はそのままなので、選択・スナップ・座標の欄は変えない（Issue #41）。
            FileOutcome::Ok(notice) => self.tell(notice),
            FileOutcome::Replaced(msg) => {
                self.drop_derived_state();
                self.session.cmdline.info(msg);
            }
            FileOutcome::Opened(notice) => {
                self.drop_derived_state();
                if self.initialized {
                    self.views.before_jump(View::of(&self.viewport));
                }
                self.fitting = Some(Fitting::new(FitTo::Shapes));
                self.tell(notice);
            }
            FileOutcome::Failed(msg) => self.session.cmdline.error(msg),
            FileOutcome::PickPrintArea => {
                let tool = Box::new(PrintAreaTool::default());
                self.session.start_tool_directly(tool, &mut self.doc);
            }
            FileOutcome::Quit => self.quitting = true,
        }
        for path in self.files.take_used() {
            // 開いたか保存したので、それまでの自動保存は要らない。
            self.autosave.discard();
            if let Some(note) = self.recent.add(&path) {
                self.session.cmdline.info(note);
            }
            // 保存はコマンドを中断しないので、描きかけはファイルに入っていない。黙っていると、入ったと
            // 思ってしまう（Issue #140）。開いたときは、コマンドがもう終わっている。
            if self.session.has_drawn_to_keep(&self.doc) {
                self.session.cmdline.warn(
                    "注意: 描きかけの図形は、まだ保存に入っていません\
                     （Enter で終えてから、もう一度保存してください）",
                );
            }
        }
        if let Some(old) = self.files.take_reopened() {
            self.autosave.take_over(old);
        }
    }

    /// ショートカットとウィンドウの終了要求を処理する。
    fn handle_file_input(&mut self, ctx: &egui::Context) {
        // ファイルダイアログの結果が届いていれば、開く・保存する（Issue #98）。
        let outcome = self.files.poll(&mut self.doc, self.session.editing());
        self.report_file_outcome(outcome);

        // 確認ダイアログ・ファイルダイアログの最中はショートカットを受け付けない。
        if !self.files.is_modal() {
            if let Some(action) = file_ops::shortcut(ctx) {
                self.request_file(PendingAction::Run(action));
            }
        }

        self.handle_dropped_files(ctx);
        self.handle_close_request(ctx);

        let outcome = self.files.show_waiting(ctx);
        self.report_file_outcome(outcome);
        let editing = self.session.editing();
        let outcome = self.files.show_confirm(ctx, &mut self.doc, editing);
        self.report_file_outcome(outcome);
        let outcome = self.files.show_recovery(ctx, &mut self.doc);
        self.report_file_outcome(outcome);
        self.end_print_picking();
        let outcome = self.files.show_print(ctx, &self.doc);
        self.report_file_outcome(outcome);

        if self.quitting {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    /// 印刷する範囲を選ぶのをやめていたら、印刷の窓を戻す。ほかのコマンドを始めていたら、窓も閉じる。
    fn end_print_picking(&mut self) {
        if !self.files.print().is_picking() {
            return;
        }
        match self.session.active_command() {
            Some("PRINT") => {}
            None => {
                let view = self.viewport.visible_model_rect();
                self.files.print().picked(None, view);
            }
            Some(_) => self.files.print().close(),
        }
    }

    /// ウィンドウの ✕ ボタン。未保存なら一旦止めて確認する。止めたら `true`。
    fn handle_close_request(&mut self, ctx: &egui::Context) -> bool {
        if !ctx.input(|i| i.viewport().close_requested()) || self.quitting {
            return false;
        }
        if self.files.is_choosing_file() {
            // ダイアログの結果を待っている間は終了しない。保存の途中で終わると変更を失い、
            // 開く途中で終わると未保存確認を済ませた意味が無くなる。
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            // 理由はモーダルの中に出す（裏のコマンドラインは目に入りにくい。Issue #102）。
            self.files.refuse_close();
            return true;
        }
        self.session.adopt_preedit();
        self.finish_panel_content();
        if self.session.refuse_unplaceable() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            return true;
        }
        self.session.keep_drawn(&mut self.doc);
        if self.doc.is_dirty() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            let editing = self.session.editing();
            let outcome = self.files.request(FileAction::Quit, &mut self.doc, editing);
            self.report_file_outcome(outcome);
        } else {
            self.quitting = true;
        }
        !self.quitting
    }

    /// ウィンドウへ落とされたファイルを開く（1 つだけ）。モーダルが出ている間は受けない。
    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        if self.files.is_modal() {
            return;
        }
        let paths: Vec<_> = ctx.input(|i| {
            let files = &i.raw.dropped_files;
            files.iter().map(|f| f.path().to_path_buf()).collect()
        });
        // 開くのは、開けるもののうち最初の 1 つ。
        match paths.iter().find(|p| file_ops::is_drawing(p)) {
            Some(path) => {
                // 変換中は `open_path` が断るので、「だけを開きます」とは言わない。
                if paths.len() > 1 && !self.session.cmdline.is_composing() {
                    self.session.cmdline.info(format!(
                        "落とされた {} 個のうち「{}」だけを開きます（ほかは開きません）",
                        paths.len(),
                        file_ops::name_of(path)
                    ));
                }
                self.open_path(path);
            }
            None => {
                if let Some(path) = paths.first() {
                    let dwg = path
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("dwg"));
                    let what_to_do = if dwg {
                        cad_core::CadError::Dwg.to_string()
                    } else {
                        ".ymc か .dxf を落としてください".to_owned()
                    };
                    self.session.cmdline.error(format!(
                        "「{}」は開けません。{what_to_do}",
                        file_ops::name_of(path)
                    ));
                }
            }
        }
    }

    /// ファイルを掴んでウィンドウの上にいる間、落とすとどうなるかを作図領域に重ねて出す。
    fn drop_overlay(&self, ui: &egui::Ui, painter: &egui::Painter, canvas: egui::Rect) {
        if self.files.is_modal() {
            return;
        }
        // 開けるものが 1 つでもあれば落とせる。パスが分からないときも落とせる側にする。
        let Some(openable) = ui.input(|i| {
            let files = &i.raw.hovered_files;
            (!files.is_empty()).then(|| {
                files
                    .iter()
                    .any(|f| f.path.as_deref().is_none_or(file_ops::is_drawing))
            })
        }) else {
            return;
        };
        let (text, color) = if openable {
            (DROP_HINT, ui.visuals().selection.stroke.color)
        } else {
            (DROP_REFUSED_HINT, ui.visuals().warn_fg_color)
        };
        painter.rect_filled(canvas, 0.0, egui::Color32::from_black_alpha(100));
        painter.rect_stroke(
            canvas.shrink(8.0),
            6.0,
            egui::Stroke::new(2.0, color),
            egui::StrokeKind::Inside,
        );
        egui::Area::new(egui::Id::new("drop_overlay"))
            .order(egui::Order::Foreground)
            .pivot(egui::Align2::CENTER_CENTER)
            .fixed_pos(canvas.center())
            .interactable(false)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.add(
                        egui::Label::new(egui::RichText::new(text).size(20.0).color(color))
                            .extend(),
                    );
                });
            });
    }

    /// ウィンドウのタイトルを、変わっていたら付け替える。
    ///
    /// egui はウィンドウへの指示を受けるたびに描き直しを頼む。毎フレーム送ると、何もしていない
    /// 間も描き続けて CPU を使う。
    fn show_title(&mut self, ctx: &egui::Context) {
        let title = self.window_title();
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }

    /// ウィンドウタイトル。ファイル名と未保存マークを出す。
    fn window_title(&self) -> String {
        let name = self.doc.path().and_then(|p| p.file_name()).map_or_else(
            || "名称未設定".to_owned(),
            |n| n.to_string_lossy().into_owned(),
        );
        let dirty = if self.doc.is_dirty() { "*" } else { "" };
        format!("{dirty}{name} — ymcad")
    }
}

impl CadApp {
    /// パネルで打ちかけている、文字の中身とパラメータの値を、図面に入れる。
    fn finish_panel_content(&mut self) {
        self.finish_parameter();
        if let Some(command) = self.properties_panel.finish_content(&self.doc) {
            self.session.apply_external(command, &mut self.doc);
        }
    }

    fn finish_parameter(&mut self) {
        if let Some(command) = self.component_panel.finish_value(&self.doc) {
            self.session.apply_external(command, &mut self.doc);
        }
        self.tell_refused_value();
    }

    /// パネルの外からコマンドを走らせる前に呼ぶ。パラメータに打ちかけた値を先に入れ、欄を離れる。
    ///
    /// リボンと画面の下は右の列より先に描くので、押したフレームでは、打ちかけの値がまだ残っている。後から入れると、
    /// UNDO が前の作業を消してやり直しも失い、EDITCOMP や分解では入れる先が無くなる。
    fn leave_parameter(&mut self, ctx: &egui::Context) {
        let Some(field) = self.component_panel.typed_field() else {
            return;
        };
        self.finish_parameter();
        ctx.memory_mut(|m| m.surrender_focus(field));
        ctx.request_repaint();
    }

    /// Ctrl+1 でプロパティパネルを開閉する。
    ///
    /// キーの持ち主はコマンドラインの扱いに従う（ADR-0035）。日本語の変換中、パネルの入力欄に
    /// フォーカスがあるとき、モーダル（未保存確認）が出ているときは奪わない。ボタンやコマンド名と
    /// 違って履歴には残さず、打ちかけの文字も捨てない（キーボードで開閉するだけの操作）。
    /// 実行中のコマンドは中断しない（開閉の他のコマンドと同じ。ADR-0037）。
    fn handle_properties_shortcut(&mut self, ctx: &egui::Context) {
        let cmdline = &self.session.cmdline;
        if !cmdline.owns_keys() || cmdline.is_composing() {
            return;
        }
        let keys = shortcuts::of("PROPERTIES");
        if ctx.input_mut(|i| keys.iter().any(|k| i.consume_shortcut(k))) {
            self.toggle_panel(Part::Properties);
        }
    }

    /// ファイル操作を差し替える（スナップショットのテストがダイアログを偽物にするため）。
    #[cfg(test)]
    pub fn set_file_ops(&mut self, files: FileOps) {
        self.files = files;
    }

    /// ファイル操作と印刷を直接触る（スナップショットのテストがプリンタを偽物にするため）。
    #[cfg(test)]
    pub fn file_ops_mut(&mut self) -> &mut FileOps {
        &mut self.files
    }

    /// 図面とセッションを直接触る（スナップショットのテストが図形を並べるため。`ui_snapshot` は別モジュール）。
    #[cfg(test)]
    pub fn parts_mut(&mut self) -> (&mut Document, &mut Session) {
        (&mut self.doc, &mut self.session)
    }
}

impl CadApp {
    /// リボンの状態（スクリーンショットのテスト用。`ui_snapshot` は別モジュールなので）。
    #[cfg(test)]
    pub fn ribbon(&self) -> &Ribbon {
        &self.ribbon
    }

    /// 表示範囲（スクリーンショットのテストが図形の画面上の位置を求めるため）。
    #[cfg(test)]
    pub fn viewport(&self) -> &Viewport {
        &self.viewport
    }

    /// 画面上端のリボンを描き、押されたコマンドを始める。
    ///
    /// **コマンド名を打つのと同じ扱い**（`Session::start_command_from_ui`）。
    /// コマンドラインのキー処理（`begin_frame`）より前に呼ぶ。押した結果（実行中の
    /// ツールや候補を出すか）を、同じフレームのコマンドラインの扱いに反映させるため。
    fn ribbon_area(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("ribbon").show(ui, |ui| {
            let active = self.session.active_command();
            let target = self.layer_target();
            let isolated = self.session.can_restore_layers(&self.doc);
            let layers = (&self.doc, target, isolated);
            let pressed = self.ribbon.show(ui, active, self.recent.list(), layers);
            if pressed.is_some() {
                self.leave_parameter(ui.ctx());
            }
            match pressed {
                Some(Press::Command(name)) => {
                    self.session.start_command_from_ui(name, &mut self.doc);
                    self.drain_session_actions();
                }
                Some(Press::Way { command, key }) => {
                    self.session.start_way_from_ui(command, key, &mut self.doc);
                    self.drain_session_actions();
                }
                Some(Press::Open(path)) => self.open_recent(&path),
                Some(Press::Layer(press)) => self.layer_pressed(press),
                None => {}
            }
        });
    }
}

impl eframe::App for CadApp {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // どの操作の処理よりも先。このフレームの操作で出た知らせを、前の知らせと分ける。
        self.session.cmdline.note_user_action(&ctx);
        self.tell_thinned(&ctx);
        self.take_pasted_shapes(&ctx);
        // 順序に依存する: `handle_file_input` が先でなければ、このフレームで開いた
        // モーダルを `begin_frame` が知らず、1 フレーム分キーを奪ってしまう（Issue #24）。
        // 一覧はこのフレームの中で閉じうるので、描く前の状態を覚える。
        self.popup_was_open = egui::Popup::is_any_open(&ctx);
        // ファイルの操作より先。変換中かを決めておかないと、変換中に図面が入れ替わる。
        self.session.set_px_len(self.viewport.px_to_model_len(1.0));
        self.text_editor.begin_frame(
            &ctx,
            &mut self.session,
            &mut self.doc,
            self.viewport.rect(),
            self.ribbon.undo_buttons(),
            self.files.is_modal(),
        );
        self.hatch_bar.begin_frame(&ctx);
        self.properties_panel.begin_frame(&ctx);
        self.handle_file_input(&ctx);
        // これも `begin_frame` より先。開いているメニューの `Esc` を、選択の解除に使わせない。
        self.context_menu.begin_frame(&ctx, self.files.is_modal());
        snap_list::close_on_escape(&ctx);
        layer_status::close_on_escape(&ctx);
        self.layer_panel.close_menu_on_escape(&ctx);
        self.drop_drag_on_escape(&ctx);
        let cmdline = &self.session.cmdline;
        self.help.begin_frame(
            &ctx,
            self.files.is_modal() || self.session.text_entry().is_some(),
            cmdline.owns_keys() && !cmdline.is_composing(),
        );
        if !self.files.is_modal() && self.session.text_entry().is_none() {
            self.session.cmdline.close_full_history_on_escape(&ctx);
        }
        self.show_title(&ctx);
        self.ribbon_area(ui);

        // ツール実行中と選択待ち中は候補を出さない。座標やオプションを打つ段階なので、
        // コマンド名の候補が出ると邪魔になる。
        let allow_suggestions = !self.session.has_active_tool();
        // 寸法入力の基点。Tab / Esc / Enter の扱いがこれで変わるので、キーを取る前に渡す。
        // 値だけの欄（OFFSET の距離）に基点は無いので、欄を出す印だけを渡す。
        let distance = self.session.takes_distance();
        let dimension_base = self
            .session
            .dimension_base()
            .or(distance.then_some(Point2::ORIGIN));
        let dimension_kind = self.session.dimension_kind();
        self.session
            .cmdline
            .set_dimension_base(dimension_base, dimension_kind);
        let escape_clears = self.session.escape_clears_typed();
        self.session.cmdline.set_escape_clears(escape_clears);
        // 文字を打っている間も、モーダルが出ているときと同じくコマンドラインを休ませる。
        let resting = self.files.is_modal() || self.session.text_entry().is_some();
        let raw_text = self.session.wants_raw_text();
        self.session
            .cmdline
            .begin_frame(&ctx, allow_suggestions, resting, raw_text);
        // Shift の一時反転（Issue #36）。キーの持ち主と変換中が決まった後、ステータスバーと
        // キャンバスより前に 1 回だけ決める（同じフレームの表示と拘束が同じ Shift の値を見る）。
        self.shift_flip = self.shift_flip_for_frame(&ctx);
        // プロンプトとヒントを描く前に伝える。
        self.session.set_shift(ctx.input(|i| i.modifiers.shift));
        // 図面への操作のキー（Ctrl+A・Ctrl+Z・Ctrl+Y・Delete・Ctrl+C など）。効く段階かは `Session` が決める。
        // 確定（Enter）より前に実行する。同じフレームに Ctrl+A と Enter が来たら、選んでから確定する。
        while let Some(key) = self.session.cmdline.next_drawing_key() {
            self.leave_parameter(&ctx);
            if key == DrawingKey::Undo
                && (self.drop_pulled_value(&ctx) || self.drop_dragged_window(&ctx))
            {
                self.session.cmdline.stop_key_repeat();
                continue;
            }
            self.session.handle_drawing_key(key, &mut self.doc);
            self.drain_session_actions();
        }
        if let Some(key) = self.session.cmdline.take_refused_copy() {
            self.session.explain_half_typed(key);
        }
        self.paste_arrived(&ctx);
        let history_room = ui.available_height() - HISTORY_LEAVES;
        egui::Panel::bottom("cmdline").show(ui, |ui| self.command_area(ui, history_room));
        egui::Panel::bottom("status").show(ui, |ui| self.status_bar(ui));
        self.side_column_area(ui);
        egui::CentralPanel::no_frame().show(ui, |ui| self.canvas(ui));
        let canvas = self.viewport.rect();
        if !self.session.cmdline.show_full_history(&ctx, canvas) {
            self.session.cmdline.show_long_notice(&ctx, canvas);
        }
        self.dynamic_input_area(&ctx);
        self.text_editor.show(
            &ctx,
            &mut self.session,
            &mut self.doc,
            &self.viewport,
            self.files.is_modal(),
        );
        self.help_area(&ctx);
        self.hatch_bar
            .show(&ctx, &mut self.session, canvas, self.files.is_modal());
        self.context_menu_area(&ctx);
        self.send_to_clipboard(&ctx);
        // このフレームで頼まれたファイルダイアログを開く。親ウィンドウに `frame` が要るので
        // ここで開く（ブロックしない。結果は次以降のフレームの `handle_file_input` が受け取る）。
        self.files.launch(Some(frame), &ctx);
        // このフレームの操作を反映した後で覚える。
        self.remember_settings(&ctx);
        self.autosave_if_due(&ctx);
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // 隠れている間（最小化など）は、これだけが呼ばれて `ui` は呼ばれない。
        if ctx.input(|i| i.viewport().visible()) != Some(false) {
            self.hidden_since = None;
            return;
        }
        self.hidden_since.get_or_insert_with(Instant::now);
        // 次に呼ばれるのは表に戻ったときかもしれないので、落ち着くのを待たずに書く。
        self.autosave.hurry();
        self.autosave_if_due(ctx);
        // 閉じる要求（タスクバーの「閉じる」）もここにしか届かない。放っておくと、未保存の確認を
        // 出さずに終わる。確認が見えるように、表へ戻す。
        if self.handle_close_request(ctx) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
    }

    fn on_exit(&mut self) {
        // 終わるときは落ち着くのを待たない。画面はもう無いので、失敗は標準エラーに出す。
        let settings = self.settings_store.flush(self.current_settings());
        self.autosave.set_drawn(self.session.drawn(&self.doc));
        let editing = self.session.editing();
        let baseline = self.files.baseline();
        let autosave = self
            .autosave
            .finish(&self.doc, baseline, editing, self.quitting);
        let printing = self.files.print().wait();
        for note in settings.into_iter().chain(autosave).chain(printing) {
            eprintln!("ymcad: {note}");
        }
    }
}

impl CadApp {
    /// 自動保存の時機なら書く。
    fn autosave_if_due(&mut self, ctx: &egui::Context) {
        let (now, left) = ctx.input(|i| {
            let left = i
                .events
                .iter()
                .any(|e| matches!(e, egui::Event::WindowFocused(false)));
            (i.time, left)
        });
        if left {
            // ほかのワークスペースへ移ると、戻るまで描き直されず `ui` も `logic` も呼ばれない
            // ことがある（Wayland）。離れるときに書いておく。
            self.autosave.hurry();
        }
        // 隠れている間は egui の時刻が止まる。隠れてからの時間を足さないと、書けなかったときに
        // 試し直す時刻が来ない。
        let hidden = self.hidden_since.map_or(0.0, |t| t.elapsed().as_secs_f64());
        self.autosave.set_drawn(self.session.drawn(&self.doc));
        let editing = self.session.editing();
        let baseline = self.files.baseline();
        let (note, wait) = self
            .autosave
            .tick(&self.doc, baseline, editing, now + hidden);
        if let Some(note) = note {
            self.session.cmdline.error(note);
        }
        if let Some(wait) = wait {
            ctx.request_repaint_after(Duration::from_secs_f64(wait));
        }
    }
}

#[cfg(test)]
mod behavior_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use cad_core::geom::tolerance::eq_len;

    #[test]
    fn draw_timer_reports_zero_when_empty() {
        let t = DrawTimer::new();
        assert_eq!(t.stats_ms(), (0.0, 0.0));
    }

    #[test]
    fn draw_timer_averages_and_takes_max() {
        let mut t = DrawTimer::new();
        t.push(Duration::from_micros(1000)); // 1.0ms
        t.push(Duration::from_micros(3000)); // 3.0ms
        let (avg, max) = t.stats_ms();
        assert!(eq_len(avg, 2.0), "平均は 2.0ms のはず: {avg}");
        assert!(eq_len(max, 3.0), "最大は 3.0ms のはず: {max}");
    }

    /// 窓を越えても古いサンプルで壊れないこと。
    #[test]
    fn draw_timer_wraps_around() {
        let mut t = DrawTimer::new();
        for _ in 0..(DrawTimer::WINDOW * 3) {
            t.push(Duration::from_micros(500));
        }
        let (avg, max) = t.stats_ms();
        assert!(eq_len(avg, 0.5));
        assert!(eq_len(max, 0.5));
    }

    /// 座標の欄は桁の多い座標で広がり、小さい座標に戻っても縮まない。
    #[test]
    fn coord_width_grows_and_never_shrinks() {
        let w = coord_width_for(COORD_MIN_WIDTH, Some(Point2::new(210.0, -159.5)));
        assert_eq!(w, COORD_MIN_WIDTH, "小さい座標は最小の幅");
        assert_eq!(
            coord_width_for(w, Some(Point2::new(-999_999.0, 0.0))),
            COORD_MIN_WIDTH,
            "-999999.0000 は 12 文字に入る"
        );
        let w = coord_width_for(w, Some(Point2::new(0.0, 12_345_678.0)));
        assert_eq!(w, "12345678.0000".len(), "大きい座標で広がる");
        assert_eq!(
            coord_width_for(w, Some(Point2::new(1.0, 1.0))),
            w,
            "縮まない"
        );
        assert_eq!(coord_width_for(w, None), w, "カーソルが無くても縮まない");
    }

    /// 長いレイヤ名は 16 文字に省略する（文字数で数える。日本語も 1 文字）。
    #[test]
    fn long_layer_names_are_ellipsized() {
        assert_eq!(ellipsize("0", 16), "0");
        assert_eq!(
            ellipsize("ちょうど十六文字のレイヤ名です。", 16),
            "ちょうど十六文字のレイヤ名です。"
        );
        let long = "とても長いレイヤの名前で後ろの表示を押し出してしまう";
        let short = ellipsize(long, 16);
        assert_eq!(short.chars().count(), 16);
        assert!(short.ends_with('…'));
        assert!(long.starts_with(short.trim_end_matches('…')));
    }

    /// 既定の図面範囲は空でないこと（ZOOM ALL が無反応にならない）。
    #[test]
    fn default_limits_are_not_empty() {
        let b = default_drawing_limits();
        assert!(!b.is_empty());
        assert!(b.width() > 0.0 && b.height() > 0.0);
    }
}
