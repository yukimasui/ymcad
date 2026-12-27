//! ファイル操作（新規 / 開く / 保存 / 名前を付けて保存）と未保存確認。
//!
//! # 未保存の変更を失わせない
//!
//! 新規・開く・終了はいずれも現在の図面を捨てる操作なので、
//! 未保存の変更があるときは必ず確認を挟む。
//!
//! 確認が必要な操作は即座に実行せず [`PendingAction`] として保留し、
//! ユーザーが「保存する / 保存しない」を選んでから実行する。
//! 「破棄しますか？」だけを聞いて保存の機会を与えない作りにはしない。
//!
//! 保存するときも、上書きでファイルから消えて、図面にも残らないものがあれば、先に聞く
//! （[`overwrite`]、ADR-0075）。
//!
//! # 2 つのファイル形式
//!
//! | 形式 | 役割 | 往復 |
//! |---|---|---|
//! | `.ymc` | **ネイティブ。既定** | 無損失 |
//! | `.dxf` | 交換用（他の CAD とのやりとり） | 非可逆。保存時に警告が出る |
//!
//! **形式は拡張子だけで決める。** 他に判別材料を持ち込まない
//! （「前回の形式を覚える」等の隠れた状態を作らない）。
//!
//! `.dxf` で開いたファイルの上書き保存は **`.dxf` のまま**にする。
//! 勝手に別の形式へ移すほうが驚きが大きい。非可逆であることは、消えるものがあるときの
//! 確認と、保存のたびに出る警告で伝える。
//!
//! # コンポーネントの編集中の保存
//!
//! どちらの形式も、編集を終えた形で書く（[`ToSave`]）。保存がある操作は、図面と一緒に
//! いまの編集（`editing`）を受け取る。
//!
//! # ファイルダイアログは UI スレッドを止めない（Issue #98、ADR-0047）
//!
//! 開く・名前を付けて保存は、ダイアログを別スレッドで開き（[`crate::file_dialog`]）、
//! 結果が届くまでアプリをモーダルにして待つ。1 フレームの流れは
//! [`FileOps::poll`]（結果を受けて開く・保存する）→ 各モーダルの描画 → 操作の要求 →
//! [`FileOps::launch`]（フレームの最後に、頼まれたダイアログを開く）。

mod overwrite;

use std::path::{Component, Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use cad_core::component::ShapeCounter;
use cad_core::geom::Aabb;
use cad_core::{dxf, native, CadError, Document, Geometry};

use overwrite::Overwrite;

use crate::autosave::{self, Recovery};
use crate::baseline::{modified, Baseline, Gone, Missing};
use crate::confirm::{Answer, Confirm};
use crate::editing::{EditSession, Edited, ToSave};
use crate::file_dialog::{
    unavailable_message, DialogBackend, DialogReply, DialogRequest, Filters, RfdDialogs,
};
use crate::notice::Notice;
use crate::print::{Decision, FileKind, PrintDesk, PrintSettings, Purpose};
use crate::shortcuts;
use crate::unseen;

/// ダイアログを待っている間、結果を見に起きる間隔。結果を送ったスレッドも再描画を起こすので、
/// これは取りこぼしの保険。
const WAITING_REPAINT: Duration = Duration::from_millis(250);

/// 交換用形式の拡張子。
const DXF_EXTENSION: &str = "dxf";

/// ネイティブ形式の拡張子。
const NATIVE_EXTENSION: &str = native::EXTENSION;

/// いまの場所に保存できなかったときに、次にすること。
const SAVE_ELSEWHERE: &str = "別の名前で保存してください（Ctrl+Shift+S）";

/// パスが交換用形式（DXF）を指しているか。
///
/// 大文字小文字は無視する（`DRAWING.DXF` も DXF として扱う）。
/// **これ以外の判別方法を作らないこと。**
fn is_dxf(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(DXF_EXTENSION))
}

/// 図面として開ける拡張子（`.ymc` / `.dxf`）か。ドロップを受けるかの判断に使う。
#[must_use]
pub fn is_drawing(path: &Path) -> bool {
    is_dxf(path)
        || path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case(NATIVE_EXTENSION))
}

/// 名前を付けて保存する名前。`.ymc` でも `.dxf` でもなければ、後ろに `.ymc` を足す。
///
/// `Path::with_extension` は使わない。「平面図 2026.12.24」の `.24` を拡張子と思って、置き換えてしまう。
fn with_known_extension(path: &Path) -> PathBuf {
    if is_drawing(path) {
        return path.to_path_buf();
    }
    let mut name = path.as_os_str().to_os_string();
    name.push(".");
    name.push(NATIVE_EXTENSION);
    PathBuf::from(name)
}

/// 人に見せるファイル名。
#[must_use]
pub fn name_of(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    name.to_string_lossy().into_owned()
}

/// 絶対パスにする。`..` を含むときは、置き場所を実体で解決して取り除く。
///
/// 文字の上で `..` を消すと、途中のディレクトリがリンクのときに別の場所を指すので、
/// ファイルシステムに聞く。ファイル名そのもののリンクはたどらない（利用者が指した名前を保つ）。
fn normalize(path: &Path) -> PathBuf {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    if !absolute.components().any(|c| c == Component::ParentDir) {
        return absolute;
    }
    let resolved = absolute
        .parent()
        .zip(absolute.file_name())
        .and_then(|(dir, name)| Some(std::fs::canonicalize(dir).ok()?.join(name)));
    resolved.unwrap_or(absolute)
}

/// ユーザーが要求したファイル操作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileAction {
    /// 新規図面。
    New,
    /// 開く。
    Open,
    /// 上書き保存（パスが無ければ名前を付けて保存になる）。
    Save,
    /// 名前を付けて保存。
    SaveAs,
    /// 印刷の窓を開く。
    Print,
    /// 印刷と同じ窓を、書き出し（PDF・SVG・PNG）のために開く。
    Export,
    /// アプリを終了する。
    Quit,
}

impl FileAction {
    /// 現在の図面を捨てる操作か。未保存確認が必要かの判断に使う。
    #[must_use]
    pub fn discards_document(self) -> bool {
        matches!(self, Self::New | Self::Open | Self::Quit)
    }

    /// 履歴表示に使うコマンド名。
    #[must_use]
    pub fn command_name(self) -> &'static str {
        match self {
            Self::New => "NEW",
            Self::Open => "OPEN",
            Self::Save => "SAVE",
            Self::SaveAs => "SAVEAS",
            Self::Print => "PRINT",
            Self::Export => "EXPORT",
            Self::Quit => "QUIT",
        }
    }
}

/// 確認待ちの操作。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PendingAction {
    /// メニュー・ショートカットから頼まれた操作。
    Run(FileAction),
    /// このパスを開く（引数・ドロップ・最近使ったファイル。ダイアログは出さない）。
    OpenPath(PathBuf),
}

impl PendingAction {
    /// 確認の窓に出す、この後に起きること。
    fn outlook(&self) -> String {
        let what = match self {
            Self::Run(FileAction::New) => "新しい図面を作ります",
            Self::Run(FileAction::Open) => "開く図面を選びます",
            Self::Run(FileAction::Save | FileAction::SaveAs) => "保存します",
            Self::Run(FileAction::Print) => "印刷します",
            Self::Run(FileAction::Export) => "書き出します",
            Self::Run(FileAction::Quit) => "終了します",
            Self::OpenPath(path) => {
                return format!("このあと、「{}」を開きます。", name_of(path));
            }
        };
        format!("このあと、{what}。")
    }
}

/// 操作の結果。コマンドラインへ出すメッセージを返す。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileOutcome {
    /// 何も起きなかった（ダイアログでキャンセルされた等）。
    Nothing,
    /// 成功（保存など）。図面はそのまま。
    Ok(Notice),
    /// 成功して、図面を入れ替えた（NEW）。表示するメッセージ。
    ///
    /// 呼び出し側は選択やスナップなど、前の図面に結びついた状態を捨てる。
    /// 保存（[`Self::Ok`]）と分けるのは、保存のたびに選択が外れていたため（Issue #41）。
    Replaced(String),
    /// [`Self::Replaced`] のうち、ファイルを読んで入れ替えた。呼び出し側は全体表示にする
    /// （Issue #113。NEW は視点を変えない）。
    Opened(Notice),
    /// 失敗。表示するメッセージ。
    Failed(String),
    /// 印刷する範囲を、図面の上で囲んでもらう。
    PickPrintArea,
    /// アプリを終了してよい。
    Quit,
}

/// ダイアログで選んだ後に何をするか。
#[derive(Clone, Debug, PartialEq, Eq)]
enum DialogPurpose {
    /// 選んだ図面を開く。
    Open,
    /// 選んだ名前で保存する。保存できたら `then` を続ける（未保存確認の「保存する」から来たとき）。
    SaveAs {
        /// 保存できた後に続ける操作。
        then: Option<PendingAction>,
    },
    /// 選んだ名前で、PDF・SVG・PNG を書く。
    Export(FileKind),
}

/// 開いているファイルダイアログ。
#[derive(Debug)]
struct OpenDialog {
    purpose: DialogPurpose,
    request: DialogRequest,
    /// 結果の届くチャネル。`None` はまだ開いていない（次の [`FileOps::launch`] で開く）。
    reply: Option<mpsc::Receiver<DialogReply>>,
}

/// 利用者に聞いていること。
#[derive(Debug)]
struct Question {
    about: About,
    window: Confirm,
}

#[derive(Debug)]
enum About {
    /// `next` の前に、未保存の変更を保存するか。
    Unsaved { next: PendingAction },
    /// `path` へ保存して、`overwrite` が消えてよいか。保存できたら `next` を続ける。
    Overwrite {
        path: PathBuf,
        overwrite: Overwrite,
        next: Option<PendingAction>,
    },
    /// もうある `path` を、書き出したもので置き換えてよいか。
    Export { path: PathBuf, kind: FileKind },
}

/// ファイル操作の状態。
#[derive(Debug)]
pub struct FileOps {
    question: Option<Question>,
    /// いまの図面の元のファイルを、開いた・保存したときの控え。
    baseline: Baseline,
    /// 開いている（または開こうとしている）ファイルダイアログ。
    dialog: Option<OpenDialog>,
    /// ダイアログを開く仕組み（テストでは差し替える）。
    backend: Box<dyn DialogBackend>,
    /// 待っている間に終了を求められ、断ったか（モーダルの中に理由を出す）。
    close_refused: bool,
    /// 開いた・保存したファイル（最近使ったファイルへ記録する分）。
    used: Vec<PathBuf>,
    /// 操作の結果より先に出す案内（未保存確認の「保存する」の結果）。
    notes: Vec<Notice>,
    /// 保存せずに終わった図面を開き直す窓（起動したときだけ。Issue #124）。
    recovery: Option<Recovery>,
    /// その窓で開いた図面の、引き継ぐもの（[`Self::take_reopened`]）。
    reopened: Option<autosave::Inherited>,
    /// 自動保存の置き場所（[`Self::protect`]）。
    autosaves: Option<autosave::Place>,
    /// 印刷の窓と、裏で動いている印刷（Issue #128）。
    print: PrintDesk,
    /// 書き出すファイルの、決まった名前。次に印刷の窓を描くところで書き始める。
    export_path: Option<PathBuf>,
}

impl Default for FileOps {
    fn default() -> Self {
        Self::new()
    }
}

impl FileOps {
    /// 初期状態。ダイアログは OS のもの（rfd）。
    #[must_use]
    pub fn new() -> Self {
        Self::with_backend(Box::new(RfdDialogs::new(Filters {
            native: NATIVE_EXTENSION,
            exchange: DXF_EXTENSION,
        })))
    }

    /// ダイアログを開く仕組みを指定して作る（テストで rfd の代わりを入れるため）。
    #[must_use]
    pub fn with_backend(backend: Box<dyn DialogBackend>) -> Self {
        Self {
            question: None,
            baseline: Baseline::default(),
            dialog: None,
            backend,
            close_refused: false,
            used: Vec::new(),
            notes: Vec::new(),
            recovery: None,
            reopened: None,
            autosaves: None,
            print: PrintDesk::default(),
            export_path: None,
        }
    }

    /// 操作の結果より先に出す案内を取り出す。
    pub fn take_notes(&mut self) -> Vec<Notice> {
        std::mem::take(&mut self.notes)
    }

    /// 前に呼んでから後に開いた・保存したファイルを、古い順に取り出す。
    pub fn take_used(&mut self) -> Vec<PathBuf> {
        std::mem::take(&mut self.used)
    }

    /// いまの図面の元のファイルを、開いた・保存したときの控え。
    #[must_use]
    pub fn baseline(&self) -> &Baseline {
        &self.baseline
    }

    /// 確認の窓（未保存・上書き）を出している最中か。
    #[must_use]
    pub fn is_confirming(&self) -> bool {
        self.question.is_some()
    }

    /// ファイルダイアログの結果を待っている最中か。
    #[must_use]
    pub fn is_choosing_file(&self) -> bool {
        self.dialog.is_some()
    }

    /// 印刷の持ち主（設定・範囲を選ぶ間のやりとり）。
    pub fn print(&mut self) -> &mut PrintDesk {
        &mut self.print
    }

    /// `purpose` の設定。
    #[must_use]
    pub fn print_settings(&self, purpose: Purpose) -> PrintSettings {
        self.print.settings(purpose)
    }

    /// 印刷の窓を `purpose` のために開く。`view` はいまの作図領域、`can_pick` は、図面の上で範囲を選べるか。
    pub fn open_print(
        &mut self,
        purpose: Purpose,
        doc: &Document,
        view: Aabb,
        can_pick: bool,
    ) -> FileOutcome {
        if self.is_modal() {
            return FileOutcome::Nothing;
        }
        match self.print.open(purpose, doc, view, can_pick) {
            Ok(()) => FileOutcome::Nothing,
            Err(why) => FileOutcome::Failed(why),
        }
    }

    /// 印刷の窓を描き、終わった印刷・書き出しを知らせる。
    ///
    /// ファイルの名前を決めている間は、窓を描かない。やめたら、同じ設定の窓に戻る。
    pub fn show_print(&mut self, ctx: &egui::Context, doc: &Document) -> FileOutcome {
        if let Some(done) = self.print.finished() {
            // 続けて終わったものは、次のフレームで知らせる。
            ctx.request_repaint();
            return done.map_or_else(FileOutcome::Failed, FileOutcome::Ok);
        }
        if self.is_confirming() || self.is_choosing_file() || self.recovery.is_some() {
            return FileOutcome::Nothing;
        }
        if let Some(path) = self.export_path.take() {
            let started = self.print.save(ctx, path, doc);
            return started.map_or(FileOutcome::Nothing, FileOutcome::Ok);
        }
        match self.print.show(ctx, doc) {
            Some(Decision::PickArea) => FileOutcome::PickPrintArea,
            Some(Decision::Name(kind)) => {
                self.choose_export_name(kind, export_name(doc, kind));
                FileOutcome::Nothing
            }
            Some(Decision::Started(notice)) => FileOutcome::Ok(notice),
            None => FileOutcome::Nothing,
        }
    }

    /// モーダル（確認かファイルダイアログ待ちか、保存せずに終わった図面の窓か、印刷の窓）の最中か。
    ///
    /// この間は作図・別のファイル操作・終了を受け付けない。ダイアログを待っている間に
    /// 図面が変わると、開く前に済ませた未保存確認が無意味になる（変更が黙って捨てられる）。
    #[must_use]
    pub fn is_modal(&self) -> bool {
        self.is_confirming()
            || self.is_choosing_file()
            || self.recovery.is_some()
            || self.print.is_open()
    }

    /// 保存せずに終わった図面を開き直す窓を出す（起動したとき）。
    pub fn offer(&mut self, recovery: Recovery) {
        self.recovery = Some(recovery);
    }

    /// `place` の自動保存を、図面の保存先にさせない。
    ///
    /// 利用者は自動保存のファイルを直接開ける。そこへ上書き保存すると、保存したつもりの図面を
    /// ymcad が後で消してしまう。
    pub fn protect(&mut self, place: Option<&autosave::Place>) {
        self.autosaves = place.cloned();
    }

    /// 自動保存から図面を開いた直後なら、引き継ぐものを取り出す。
    pub fn take_reopened(&mut self) -> Option<autosave::Inherited> {
        self.reopened.take()
    }

    /// 操作を要求する。未保存なら確認を挟み、そうでなければ即実行する。
    ///
    /// ファイルダイアログを待っている間は何もしない（二重に開かない・待っている間に図面を
    /// 入れ替えない）。保存せずに終わった図面の窓が出ている間も同じ。
    pub fn request(
        &mut self,
        action: FileAction,
        doc: &mut Document,
        editing: Option<&EditSession>,
    ) -> FileOutcome {
        if self.is_choosing_file() || self.recovery.is_some() {
            return FileOutcome::Nothing;
        }
        if action.discards_document() && doc.is_dirty() {
            self.ask_to_save(PendingAction::Run(action), doc, editing);
            return FileOutcome::Nothing;
        }
        self.execute(action, doc, editing)
    }

    /// `path` を開くことを要求する（引数・ドロップ・最近使ったファイル）。
    ///
    /// [`FileAction::Open`] と同じく、未保存なら確認を挟む。相対パスはここで絶対パスにする
    /// （保存先として覚えるので、作業ディレクトリに依存させない）。
    pub fn request_open_path(
        &mut self,
        path: &Path,
        doc: &mut Document,
        editing: Option<&EditSession>,
    ) -> FileOutcome {
        if self.is_choosing_file() {
            return FileOutcome::Nothing;
        }
        let path = normalize(path);
        if let Some(recovery) = &mut self.recovery {
            // 起動の引数。窓を閉じてから開く。
            recovery.open_later(path);
            return FileOutcome::Nothing;
        }
        if doc.is_dirty() {
            self.ask_to_save(PendingAction::OpenPath(path), doc, editing);
            return FileOutcome::Nothing;
        }
        self.open(doc, &path)
    }

    /// 開く。開けたら、使ったファイルに数える。
    fn open(&mut self, doc: &mut Document, path: &Path) -> FileOutcome {
        // 読む前に調べる。読んでいる間に変わっても、上書きする前に気づける。
        let modified = modified(path);
        match load(path) {
            Ok((loaded, missing, notice)) => {
                *doc = loaded;
                self.print.drawing_replaced();
                self.baseline = Baseline { modified, missing };
                self.used.push(path.to_path_buf());
                FileOutcome::Opened(notice)
            }
            Err(_) if path.try_exists().is_ok_and(|exists| !exists) => {
                FileOutcome::Failed(format!("見つかりません: {}", path.display()))
            }
            Err(e) => {
                FileOutcome::Failed(format!("読み込みに失敗しました: {}: {e}", path.display()))
            }
        }
    }

    /// いまの保存先に上書きする。保存先が無ければ選んでもらう。保存できたら `next` を続ける。
    fn save(
        &mut self,
        next: Option<PendingAction>,
        doc: &mut Document,
        editing: Option<&EditSession>,
    ) -> FileOutcome {
        match doc.path().map(Path::to_path_buf) {
            Some(path) => self.save_to(path, None, next, doc, editing),
            None => {
                self.choose_name(suggested_name(doc, &self.baseline), next);
                FileOutcome::Nothing
            }
        }
    }

    /// `path` に保存する。上書きで消えるものがあれば、先に聞く。保存できたら `next` を続ける。
    ///
    /// `agreed` は、消えてよいと利用者が決めたもの。聞いている間にファイルが変わって、消えるものが
    /// 違ってきたら、もう一度聞く。
    fn save_to(
        &mut self,
        path: PathBuf,
        agreed: Option<Overwrite>,
        next: Option<PendingAction>,
        doc: &mut Document,
        editing: Option<&EditSession>,
    ) -> FileOutcome {
        if self.autosaves.as_ref().is_some_and(|a| a.owns(&path)) {
            return FileOutcome::Failed(format!(
                "自動保存のファイルには保存できません（ymcad が後で消すため）: {}\n  {SAVE_ELSEWHERE}",
                path.display()
            ));
        }
        let overwrite = Overwrite::of(&path, doc.path(), &self.baseline);
        if let Some(overwrite) = overwrite.filter(|o| agreed.as_ref() != Some(o)) {
            self.ask_to_overwrite(path, overwrite, agreed.is_some(), next);
            return FileOutcome::Nothing;
        }
        let saved = match write(doc, editing, &path) {
            Ok(saved) => saved,
            // 書けない場所だったなら、別の場所には書ける。図面のせいなら、どこにも書けない。
            Err(e @ CadError::Io(_)) => {
                return FileOutcome::Failed(format!(
                    "保存に失敗しました: {}: {e}\n  {SAVE_ELSEWHERE}",
                    path.display()
                ))
            }
            Err(e) => return FileOutcome::Failed(format!("保存に失敗しました: {e}")),
        };
        // ファイルの中身が、図面と同じになった。
        self.baseline = Baseline {
            modified: modified(&path),
            missing: Missing::default(),
        };
        self.used.push(path);
        match next {
            None => FileOutcome::Ok(saved),
            // 元の操作（NEW / OPEN / QUIT）へ進む。保存の結果は、続きが開けても失敗しても
            // 消えないように積む。直し方は除く。確認で見せてあり、進んだ先の図面ではもうできない。
            //
            // **未保存かどうかは見直さない。** 編集を終えられないまま保存すると未保存のまま残る
            // （[`write`]）ので、見直すと同じ確認が何度も出て、元の操作へ進めなくなる。
            Some(next) => {
                self.notes.push(Notice { fix: None, ..saved });
                self.proceed(next, doc, editing)
            }
        }
    }

    /// 未保存の変更を、`next` の前に保存するか聞く。
    fn ask_to_save(&mut self, next: PendingAction, doc: &Document, editing: Option<&EditSession>) {
        let name = doc
            .path()
            .map_or_else(|| "(名称未設定)".to_owned(), name_of);
        // 保存した後の案内は、次の操作（終了など）で見えなくなるので、選ぶ前に伝える。
        let edited = editing.and_then(|e| ToSave::new(doc, Some(e)).finish().edited);
        let window = Confirm {
            title: "保存されていない変更があります".to_owned(),
            lines: vec![format!("{name} の変更を保存しますか？"), next.outlook()],
            warning: edited.and_then(|e| e.warning_before_saving()),
            safe: "保存する",
            lossy: "保存しない",
        };
        let about = About::Unsaved { next };
        self.question = Some(Question { about, window });
    }

    /// `path` へ保存して、`overwrite` が消えてよいか聞く。`again` は、聞き直すとき。
    fn ask_to_overwrite(
        &mut self,
        path: PathBuf,
        overwrite: Overwrite,
        again: bool,
        next: Option<PendingAction>,
    ) {
        let mut window = overwrite.window(&path);
        window
            .lines
            .extend(next.as_ref().map(PendingAction::outlook));
        // 同じ窓がもう一度出るので、言わないと、押せなかったように見える。
        window.warning = again.then(|| "聞いている間に、ファイルが変わりました。".to_owned());
        let about = About::Overwrite {
            path,
            overwrite,
            next,
        };
        self.question = Some(Question { about, window });
    }

    /// もうある `path` を、書き出したもので置き換えてよいか聞く。
    fn ask_to_replace(&mut self, path: PathBuf, kind: FileKind) {
        let window = Confirm {
            title: format!("「{}」はもうあります", name_of(&path)),
            lines: vec!["置き換えると、いまの中身は元に戻せません。".to_owned()],
            warning: None,
            safe: "別の名前にする",
            lossy: "置き換える",
        };
        let about = About::Export { path, kind };
        self.question = Some(Question { about, window });
    }

    /// 確認の済んだ操作を実行する。
    fn proceed(
        &mut self,
        pending: PendingAction,
        doc: &mut Document,
        editing: Option<&EditSession>,
    ) -> FileOutcome {
        match pending {
            PendingAction::Run(action) => self.execute(action, doc, editing),
            PendingAction::OpenPath(path) => self.open(doc, &path),
        }
    }

    /// 頼まれたファイルダイアログを開く。フレームの最後に呼ぶ（親ウィンドウに `frame` が要るため）。
    ///
    /// ブロックしない。結果は [`Self::poll`] で受け取る。
    pub fn launch(&mut self, parent: Option<&eframe::Frame>, ctx: &egui::Context) {
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        if dialog.reply.is_none() {
            dialog.reply = Some(self.backend.spawn(dialog.request.clone(), parent, ctx));
        }
    }

    /// ファイルダイアログの結果が届いていれば、選んだファイルを開く・保存する。
    pub fn poll(&mut self, doc: &mut Document, editing: Option<&EditSession>) -> FileOutcome {
        let Some(OpenDialog {
            reply: Some(rx), ..
        }) = &self.dialog
        else {
            return FileOutcome::Nothing;
        };
        let reply = match rx.try_recv() {
            Ok(reply) => Some(reply),
            Err(mpsc::TryRecvError::Empty) => return FileOutcome::Nothing,
            // ダイアログのスレッドが結果を送らずに終わった（panic など）。portal・zenity が無い
            // せいではないので、zenity の入れ方は案内しない（Issue #102）。
            Err(mpsc::TryRecvError::Disconnected) => None,
        };
        let Some(OpenDialog {
            purpose, request, ..
        }) = self.dialog.take()
        else {
            return FileOutcome::Nothing;
        };
        self.close_refused = false;
        match reply {
            Some(reply) => self.finish_dialog(purpose, &request, reply, doc, editing),
            None => FileOutcome::Failed(format!(
                "「{}」のダイアログが結果を返さずに終わりました。もう一度お試しください",
                request.title()
            )),
        }
    }

    /// ダイアログの結果を受けて、今までの「開く」「名前を付けて保存」の後半を流す。
    fn finish_dialog(
        &mut self,
        purpose: DialogPurpose,
        request: &DialogRequest,
        reply: DialogReply,
        doc: &mut Document,
        editing: Option<&EditSession>,
    ) -> FileOutcome {
        let path = match reply {
            DialogReply::Picked(path) => path,
            DialogReply::Cancelled => {
                if let DialogPurpose::SaveAs { then: Some(next) } = purpose {
                    // 未保存確認の「保存する」から来た保存をキャンセルした。確認へ戻す
                    // （今までどおり。元の操作へ進まず、「保存しない」も選び直せる）。
                    self.ask_to_save(next, doc, editing);
                }
                return FileOutcome::Nothing;
            }
            DialogReply::Unavailable(reason) => {
                return FileOutcome::Failed(unavailable_message(request, &reason));
            }
        };
        match purpose {
            DialogPurpose::Open => self.open(doc, &path),
            DialogPurpose::SaveAs { then } => {
                let named = with_known_extension(&path);
                // 選んだ名前のままなら、置き換えてよいかは OS のダイアログがもう聞いている。
                let agreed = (named == path)
                    .then(|| Overwrite::of(&named, doc.path(), &self.baseline))
                    .flatten();
                self.save_to(named, agreed, then, doc, editing)
            }
            DialogPurpose::Export(kind) => {
                let named = with_export_extension(&path, kind);
                // 選んだ名前のままなら、置き換えてよいかは OS のダイアログがもう聞いている。
                if named != path && named.try_exists().unwrap_or(false) {
                    self.ask_to_replace(named, kind);
                } else {
                    self.export_path = Some(named);
                }
                FileOutcome::Nothing
            }
        }
    }

    /// 名前を付けて保存のダイアログを頼む。保存できたら `then` を続ける。
    fn choose_name(&mut self, suggested: PathBuf, then: Option<PendingAction>) {
        let request = DialogRequest::Save { suggested };
        self.start_dialog(DialogPurpose::SaveAs { then }, request);
    }

    /// 書き出すファイルの名前を決めるダイアログを頼む。
    fn choose_export_name(&mut self, kind: FileKind, suggested: PathBuf) {
        let request = DialogRequest::Export { kind, suggested };
        self.start_dialog(DialogPurpose::Export(kind), request);
    }

    /// ファイルダイアログを頼む。実際に開くのは [`Self::launch`]。
    fn start_dialog(&mut self, purpose: DialogPurpose, request: DialogRequest) {
        self.dialog = Some(OpenDialog {
            purpose,
            request,
            reply: None,
        });
        self.close_refused = false;
    }

    /// ダイアログを待っている間に終了を求められた（✕）。断った理由をモーダルの中に出す。
    ///
    /// コマンドラインはモーダルの暗い背景の下にあって目に入りにくいので、そこには出さない
    /// （Issue #102）。
    pub fn refuse_close(&mut self) {
        if self.dialog.is_some() {
            self.close_refused = true;
        }
    }

    /// ファイルダイアログを待っている間のモーダルを描く。
    ///
    /// ダイアログは別のウィンドウ（OS のもの）なので、ここには選ぶ部品は無い。ダイアログが
    /// 見当たらない・返ってこないときのために「待つのをやめる」だけ置く。
    pub fn show_waiting(&mut self, ctx: &egui::Context) -> FileOutcome {
        let Some(dialog) = &self.dialog else {
            return FileOutcome::Nothing;
        };
        let title = dialog.request.title();
        let heading = dialog.request.waiting_heading();
        let instruction = dialog.request.waiting_instruction();
        let close_refused = self.close_refused;
        // 裏の部品へキーが流れないよう、確認のモーダルと同じキーを奪う。
        ctx.input_mut(|i| {
            for key in [egui::Key::Enter, egui::Key::Space, egui::Key::Escape] {
                i.consume_key(egui::Modifiers::NONE, key);
            }
        });
        let mut abandon = false;
        egui::Modal::new(egui::Id::new("choosing_file"))
            .backdrop_color(egui::Color32::from_black_alpha(150))
            .show(ctx, |ui| {
                ui.set_width(540.0); // 案内の 1 文が折り返さない幅
                ui.heading(heading);
                ui.add_space(6.0);
                ui.label(instruction);
                ui.label("終わるまで、作図・ファイル操作・終了は止めています。");
                ui.add_space(6.0);
                ui.label(
                    "ダイアログが見当たらないときは、他のウィンドウの後ろに隠れていないか\
                     確かめてください。それでも見つからないときは「待つのをやめる」を押してください。",
                );
                if close_refused {
                    ui.add_space(6.0);
                    ui.colored_label(
                        ui.visuals().warn_fg_color,
                        "ダイアログを閉じるまで終了できません。ダイアログで選ぶかキャンセルしてから、\
                         もう一度終了してください。",
                    );
                }
                ui.add_space(10.0);
                if ui
                    .button("待つのをやめる")
                    .on_hover_text(
                        "ダイアログが見つからない・閉じないときに使います。\
                         後からダイアログで選んでも反映されません",
                    )
                    .clicked()
                {
                    abandon = true;
                }
            });
        // 待っている間も結果を受け取れるよう、ときどき起こす（結果を送ったスレッドも起こす）。
        ctx.request_repaint_after(WAITING_REPAINT);
        if abandon {
            self.dialog = None;
            self.close_refused = false;
            // 自分で選んだ操作なので、エラー（赤）にはしない（Issue #102）。
            return FileOutcome::Ok(Notice::new(format!(
                "「{title}」の結果を待つのをやめました。開いたままのダイアログで選んでも反映されません"
            )));
        }
        FileOutcome::Nothing
    }

    /// 保存せずに終わった図面を開き直す窓を描く。
    pub fn show_recovery(&mut self, ctx: &egui::Context, doc: &mut Document) -> FileOutcome {
        let Some(choice) = self.recovery.as_mut().and_then(|r| r.show(ctx)) else {
            return FileOutcome::Nothing;
        };
        self.recovery = None;
        match choice {
            autosave::Choice::Opened(reopened) => {
                *doc = reopened.doc;
                self.print.drawing_replaced();
                self.baseline = reopened.baseline;
                self.reopened = Some(reopened.inherited);
                let mut notice = reopened.notice;
                // Ctrl+S で元の .dxf に書き戻すことになるので、開いたときと同じ案内をする。
                if doc.path().is_some_and(is_dxf) {
                    let missing = &self.baseline.missing;
                    // 「消えるもの」とは言わない。急に終わったせいで、もう消えたように読める。
                    let only_there = missing.describe("元のファイルにだけあるもの");
                    let as_lines = missing.drawn.as_ref();
                    let as_lines = as_lines.map(|list| {
                        format!("上書きすると{}になるもの: {list}", missing.drawn_as())
                    });
                    for line in only_there.into_iter().chain(as_lines) {
                        notice.warn(&line);
                    }
                    explain_dxf(&mut notice, missing);
                }
                FileOutcome::Opened(notice)
            }
            autosave::Choice::Closed { kept, then } => {
                if kept {
                    self.notes.push(Notice::new(
                        "保存せずに終わった図面は、残してあります。次に起動したときにまた出ます",
                    ));
                }
                then.map_or(FileOutcome::Nothing, |path| self.open(doc, &path))
            }
        }
    }

    /// 確認の窓を描く。選ばれたら、その続きをして結果を返す。
    pub fn show_confirm(
        &mut self,
        ctx: &egui::Context,
        doc: &mut Document,
        editing: Option<&EditSession>,
    ) -> FileOutcome {
        let Some(answer) = self.question.as_ref().and_then(|q| q.window.show(ctx)) else {
            return FileOutcome::Nothing;
        };
        let Some(Question { about, .. }) = self.question.take() else {
            return FileOutcome::Nothing;
        };
        match (about, answer) {
            (_, Answer::Cancel) => FileOutcome::Nothing,
            (About::Unsaved { next }, Answer::Safe) => self.save(Some(next), doc, editing),
            (About::Unsaved { next }, Answer::Lossy) => self.proceed(next, doc, editing),
            (
                About::Overwrite {
                    path,
                    overwrite,
                    next,
                },
                Answer::Safe,
            ) => {
                self.choose_name(overwrite.instead(&path), next);
                FileOutcome::Nothing
            }
            (
                About::Overwrite {
                    path,
                    overwrite,
                    next,
                },
                Answer::Lossy,
            ) => self.save_to(path, Some(overwrite), next, doc, editing),
            (About::Export { path, kind }, Answer::Safe) => {
                self.choose_export_name(kind, path);
                FileOutcome::Nothing
            }
            (About::Export { path, .. }, Answer::Lossy) => {
                self.export_path = Some(path);
                FileOutcome::Nothing
            }
        }
    }

    /// 確認を挟まずに実行する。ダイアログが要る操作は、ダイアログを頼んで `Nothing` を返す。
    fn execute(
        &mut self,
        action: FileAction,
        doc: &mut Document,
        editing: Option<&EditSession>,
    ) -> FileOutcome {
        match action {
            FileAction::New => {
                *doc = Document::new();
                self.print.drawing_replaced();
                self.baseline = Baseline::default();
                FileOutcome::Replaced("新規図面を作成しました".to_owned())
            }
            FileAction::Open => {
                self.start_dialog(DialogPurpose::Open, DialogRequest::Open);
                FileOutcome::Nothing
            }
            FileAction::Save => self.save(None, doc, editing),
            FileAction::SaveAs => {
                self.choose_name(suggested_name(doc, &self.baseline), None);
                FileOutcome::Nothing
            }
            // 作図領域が要るので、[`Self::open_print`] で開く。
            FileAction::Print | FileAction::Export => FileOutcome::Nothing,
            FileAction::Quit => FileOutcome::Quit,
        }
    }
}

/// 書き出すダイアログに、最初に入れておく名前。図面と同じ場所の、図面と同じ名前。
fn export_name(doc: &Document, kind: FileKind) -> PathBuf {
    let Some(path) = doc.path() else {
        return PathBuf::from(format!("drawing.{}", kind.extension()));
    };
    let stem = if is_drawing(path) {
        path.with_extension("")
    } else {
        path.to_path_buf()
    };
    with_extension_added(&stem, kind)
}

/// 書き出せる拡張子（`.pdf`・`.svg`・`.png`）で終わらなければ、選んである形のものを後ろに足す。
/// 「平面図.ymc」と打っても、図面には上書きしない。PNG を選んで「図.svg」と打てば SVG になる。
fn with_export_extension(path: &Path, kind: FileKind) -> PathBuf {
    if FileKind::of(path).is_some() {
        path.to_path_buf()
    } else {
        with_extension_added(path, kind)
    }
}

fn with_extension_added(path: &Path, kind: FileKind) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".");
    name.push(kind.extension());
    PathBuf::from(name)
}

/// 名前を付けて保存のダイアログに、最初に入れておく名前。上書きすると消えるもののある DXF なら、`.ymc` を
/// 勧める。
///
/// 元のファイルが変わったかは調べない。つながらない共有フォルダにあると返ってこないので、別の場所へ
/// 保存して逃がすこともできなくなる。
fn suggested_name(doc: &Document, baseline: &Baseline) -> PathBuf {
    match doc.path() {
        None => PathBuf::from(format!("drawing.{NATIVE_EXTENSION}")),
        Some(path) if is_dxf(path) && !baseline.missing.is_nothing() => {
            overwrite::native_name(path)
        }
        Some(path) => with_known_extension(path),
    }
}

/// ファイルを読む。返すのは、図面と、元のファイルにだけあるものと、案内。
fn load(path: &Path) -> cad_core::Result<(Document, Missing, Notice)> {
    // DXF の警告は、ymcad で表せず近似・欠落したもの（ADR-0050）。
    // .ymc の警告は、前の版が壊したファイルを直して開いたとき（ADR-0067）。
    let dxf = is_dxf(path);
    let (mut loaded, warnings, missing) = if dxf {
        let report = dxf::read::read_from_file(path)?;
        (report.document, report.warnings, Missing::of(&report.lost))
    } else {
        let (document, warnings) = native::read::read_file_with_warnings(path)?;
        (document, warnings, Missing::default())
    };
    loaded.mark_saved(Some(path.to_path_buf()));
    let mut notice = Notice::new(format!("開きました: {}", path.display()));
    if dxf && shows_nothing(&loaded) {
        notice.warn("ymcad で表示できる図形がありませんでした");
    }
    // 書き出しの警告と同じく、黙って落とさず必ず伝える (ADR-0021)。
    for warning in &warnings {
        notice.warn(warning);
    }
    if dxf {
        unseen::explain_opened(&mut notice, &loaded);
        explain_dxf(&mut notice, &missing);
    }
    unseen::explain_frames(&mut notice, &loaded);
    Ok((loaded, missing, notice))
}

/// 画面に出る形が 1 つも無いか。文字だけのブロックの配置は、図形として数えても何も出ない。
fn shows_nothing(doc: &Document) -> bool {
    let defs = doc.definitions();
    let mut counter = ShapeCounter::new(defs, doc.layers());
    doc.entities().iter().all(|(_, e)| match e.geom {
        // 範囲を求めると中身を全部開くので、数だけを見る。
        Geometry::Instance(_) => counter.count(e).total == 0,
        _ => e.bbox(defs).is_empty(),
    })
}

/// `path` に書く。上書きしてよいかは、呼ぶ前に確かめておく。
///
/// 編集を終えられないまま保存したときだけは、保存先を覚えても**未保存のままにする**。
/// 開き直すと入口の配置が無くなっているので、保存済みにすると、終了や「開く」の前の確認が
/// 出ずに、配置ごと失う（ADR-0067 の決定 10）。
fn write(
    doc: &mut Document,
    editing: Option<&EditSession>,
    path: &Path,
) -> cad_core::Result<Notice> {
    // 編集中のコンポーネントは、写しの上で編集を終えてから書く。`doc` は編集中のまま。
    let drawing = ToSave::new(doc, editing).finish();
    // 拡張子で形式を決める。DXF だけが警告を返す。
    let warnings = if is_dxf(path) {
        dxf::write::write_to_file(&drawing.doc, path)?
    } else {
        native::write::write_to_file(&drawing.doc, path)?;
        Vec::new()
    };

    let mut notice = Notice::new(format!("保存しました: {}", path.display()));
    let edited = drawing.edited.as_ref();
    if let Some(note) = edited.and_then(Edited::note) {
        notice.add(&note);
    }
    // DXF R12 で表現できず近似したものは黙って落とさず必ず伝える (ADR-0021)。
    // ネイティブ形式は無損失なので、ここに来る警告は無い。
    for warning in &warnings {
        notice.warn(warning);
    }
    let path = Some(path.to_path_buf());
    if let Some(loose) = edited.and_then(Edited::warning_after_saving) {
        // すぐ後に直し方が続くように、最後に置く。
        notice.warn(&loose);
        notice.fix = edited.and_then(Edited::fix_after_saving);
        doc.mark_unsaved(path);
    } else {
        doc.mark_saved(path);
    }
    Ok(notice)
}

/// DXF から開いた図面に、残し方の案内を足す。
///
/// 図面に無いものがあるときは、上書きすると消えることも伝える。聞かれるのは上書きするときなので
/// （[`Overwrite`]）、それまでに知っておけるように、開いた時点で言う。
fn explain_dxf(notice: &mut Notice, missing: &Missing) {
    const KEEP: &str = "ymcad の図面として残すなら .ymc で保存してください（Ctrl+Shift+S）";
    if missing.is_nothing() {
        notice.add(&format!("DXF は交換用の形式です。{KEEP}"));
        return;
    }
    let gone = match missing.gone {
        Gone::Nothing => None,
        Gone::Unread(_) | Gone::Unknown => Some("読み込まなかったもの"),
        Gone::Looks(_) => Some("表せない見た目"),
        Gone::Both(_) => Some("読み込まなかったものと表せない見た目"),
    };
    let gone = gone.map(|what| format!("{what}は、元のファイルから消えます。"));
    let drawn = missing.drawn_kinds();
    let drawn = drawn.map(|kinds| format!("{kinds}は{}になります。", missing.drawn_as()));
    let keep = if drawn.is_some() {
        "元の DXF を残すなら .ymc で保存してください（Ctrl+Shift+S）"
    } else {
        KEEP
    };
    let then: String = gone.into_iter().chain(drawn).collect();
    let line = format!("上書きすると、{then}{keep}");
    if notice.warning.is_some() {
        notice.fix = Some(line);
    } else {
        // 作図線だけなら、開いた時点では何も変わっていないので、警告が無い（`fix` は警告の続きにしか出ない）。
        notice.add(&line);
    }
}

/// このフレームのキー入力からファイル操作を拾う。
///
/// `Ctrl+N` / `Ctrl+O` / `Ctrl+S` / `Ctrl+Shift+S` / `Ctrl+P` / `Ctrl+Q`（キーは `shortcuts` の表）。
#[must_use]
pub fn shortcut(ctx: &egui::Context) -> Option<FileAction> {
    // 名前を付けて保存を先に判定する。`consume_shortcut` は余分な Shift を無視するので、
    // Ctrl+S を先に見ると Ctrl+Shift+S も上書き保存になる。
    const ACTIONS: [(&str, FileAction); 6] = [
        ("SAVEAS", FileAction::SaveAs),
        ("SAVE", FileAction::Save),
        ("OPEN", FileAction::Open),
        ("NEW", FileAction::New),
        ("PRINT", FileAction::Print),
        ("QUIT", FileAction::Quit),
    ];
    ctx.input_mut(|i| {
        ACTIONS
            .into_iter()
            .find(|(name, _)| shortcuts::of(name).iter().any(|k| i.consume_shortcut(k)))
            .map(|(_, action)| action)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discarding_actions_are_identified() {
        assert!(FileAction::New.discards_document());
        assert!(FileAction::Open.discards_document());
        assert!(FileAction::Quit.discards_document());
        assert!(!FileAction::Save.discards_document());
        assert!(!FileAction::SaveAs.discards_document());
    }

    #[test]
    fn starts_without_confirmation() {
        assert!(!FileOps::new().is_confirming());
    }

    /// 変更が無ければ確認を挟まずに新規作成すること。
    #[test]
    fn new_on_clean_document_runs_immediately() {
        let mut doc = Document::new();
        let mut ops = FileOps::new();
        assert!(!doc.is_dirty());

        let outcome = ops.request(FileAction::New, &mut doc, None);
        assert!(
            matches!(outcome, FileOutcome::Replaced(_)),
            "新規作成は図面の入れ替え"
        );
        assert!(!ops.is_confirming());
    }

    /// 未保存の変更があれば確認を挟むこと。
    #[test]
    fn new_on_dirty_document_asks_first() {
        use cad_core::command::AddEntities;
        use cad_core::geom::{Line, Point2};
        use cad_core::{Entity, Geometry, LayerId};

        let mut doc = Document::new();
        doc.apply(Box::new(AddEntities::one(
            "LINE",
            Entity::new(
                Geometry::Line(Line::new(Point2::ORIGIN, Point2::new(1.0, 0.0))),
                LayerId::ZERO,
            ),
        )))
        .unwrap();
        assert!(doc.is_dirty());

        let mut ops = FileOps::new();
        let outcome = ops.request(FileAction::New, &mut doc, None);
        assert_eq!(outcome, FileOutcome::Nothing, "即座には実行しない");
        assert!(ops.is_confirming(), "確認を待つ");
        assert_eq!(doc.entities().len(), 1, "図面はまだ捨てられていない");
    }

    /// 変更が無ければ終了要求はそのまま通ること。
    #[test]
    fn quit_on_clean_document_passes_through() {
        let mut doc = Document::new();
        let mut ops = FileOps::new();
        assert_eq!(
            ops.request(FileAction::Quit, &mut doc, None),
            FileOutcome::Quit
        );
    }

    /// 確認の窓は、この後に起きることをふつうの文で言う。
    #[test]
    fn what_comes_next_is_a_plain_sentence() {
        let open = PendingAction::OpenPath(PathBuf::from("/d/間取り.ymc"));
        for (next, said) in [
            (
                PendingAction::Run(FileAction::New),
                "このあと、新しい図面を作ります。",
            ),
            (
                PendingAction::Run(FileAction::Open),
                "このあと、開く図面を選びます。",
            ),
            (
                PendingAction::Run(FileAction::Quit),
                "このあと、終了します。",
            ),
            (open, "このあと、「間取り.ymc」を開きます。"),
        ] {
            assert_eq!(next.outlook(), said);
        }
    }

    // ---- 形式の振り分け -------------------------------------------------

    /// 交換用形式（DXF）と判定されるのは `.dxf` だけであること。
    #[test]
    fn only_the_dxf_extension_selects_the_exchange_format() {
        for p in ["a.dxf", "/tmp/図面.dxf", "a.b.dxf"] {
            assert!(is_dxf(Path::new(p)), "{p} は DXF のはず");
        }
        for p in [
            "a.ymc",
            "/tmp/図面.ymc",
            "a",         // 拡張子なし
            "a.dxf.ymc", // 末尾が .ymc
            "dxf",       // 拡張子ではなくファイル名
            "a.dwg",     // 別形式
        ] {
            assert!(!is_dxf(Path::new(p)), "{p} は DXF でないはず");
        }
    }

    /// 大文字小文字を無視すること。
    ///
    /// 他の CAD が `.DXF` で書き出すことがあるので、拾えないと開けなくなる。
    #[test]
    fn the_dxf_extension_is_matched_case_insensitively() {
        for p in ["a.DXF", "a.Dxf", "a.dXf"] {
            assert!(is_dxf(Path::new(p)), "{p} は DXF のはず");
        }
    }

    /// 拡張子が 2 つの形式で衝突していないこと。
    #[test]
    fn the_two_extensions_are_distinct() {
        assert_ne!(NATIVE_EXTENSION, DXF_EXTENSION);
        assert_eq!(
            NATIVE_EXTENSION, "ymc",
            "既存ファイルが開けなくなるので変えない"
        );
    }

    /// 名前を付けて保存で足す拡張子。点の後ろを拡張子と思って置き換えない。
    #[test]
    fn a_name_gets_the_native_extension_unless_it_has_a_known_one() {
        for (typed, saved) in [
            ("/d/図面", "/d/図面.ymc"),
            ("/d/平面図 2026.12.24", "/d/平面図 2026.12.24.ymc"),
            ("/d/ver1.2", "/d/ver1.2.ymc"),
            ("/d/元.dwg", "/d/元.dwg.ymc"),
            ("/d/図面.ymc", "/d/図面.ymc"),
            ("/d/図面.YMC", "/d/図面.YMC"),
            ("/d/図面.Dxf", "/d/図面.Dxf"),
        ] {
            assert_eq!(with_known_extension(Path::new(typed)), Path::new(saved));
        }
    }

    /// 保存が形式ごとに正しく振り分けられ、読み戻せること。
    #[test]
    fn writing_dispatches_on_the_extension() {
        use cad_core::command::AddEntities;
        use cad_core::geom::{Line, Point2};
        use cad_core::{Entity, Geometry, LayerId};

        // 落ちても消えるよう、Drop で消える一時ディレクトリを使う。
        let dir = crate::test_util::TempDir::new("fileops");

        let mut doc = Document::new();
        doc.apply(Box::new(AddEntities::one(
            "LINE",
            Entity::new(
                Geometry::Line(Line::new(Point2::ORIGIN, Point2::new(3.0, 4.0))),
                LayerId::ZERO,
            ),
        )))
        .unwrap();

        // ネイティブ形式。
        let ymc = dir.join("drawing.ymc");
        assert!(write(&mut doc, None, &ymc).is_ok());
        assert!(!doc.is_dirty(), "保存済みになること");
        assert_eq!(doc.path(), Some(ymc.as_path()), "保存先が記録されること");
        assert!(
            native::read::read_from_file(&ymc).is_ok(),
            "ネイティブ形式として読めること"
        );

        // 交換用形式。
        let dxf_path = dir.join("drawing.dxf");
        assert!(write(&mut doc, None, &dxf_path).is_ok());
        assert!(
            dxf::read::read_from_file(&dxf_path).is_ok(),
            "DXF として読めること"
        );
        assert_eq!(
            doc.path(),
            Some(dxf_path.as_path()),
            "保存先が DXF へ移ること（以降の上書き保存も DXF のまま）"
        );
    }

    /// **ネイティブ形式の保存では警告が出ないこと。**
    ///
    /// 作図線とグループを含む図面は DXF では警告が出る。同じ図面を
    /// ネイティブ形式で保存したときに警告が出ないことが、無損失であることの表れ。
    #[test]
    fn native_save_reports_no_warnings_where_dxf_does() {
        use cad_core::command::{AddEntities, CreateGroup};
        use cad_core::geom::{Point2, Vec2, Xline};
        use cad_core::{Entity, EntityId, Geometry, LayerId};

        let dir = crate::test_util::TempDir::new("warn");

        let mut doc = Document::new();
        let x = Xline::new(Point2::ORIGIN, Vec2::new(1.0, 1.0)).expect("作図線");
        doc.apply(Box::new(AddEntities::one(
            "XLINE",
            Entity::new(Geometry::Xline(x), LayerId::ZERO),
        )))
        .unwrap();
        let ids: Vec<EntityId> = doc.entities().ids().collect();
        doc.apply(Box::new(CreateGroup::new("GROUP", "組", ids)))
            .unwrap();

        let mut save = |name| {
            let path = dir.join(name);
            let notice = write(&mut doc, None, &path).expect("書ける");
            let done = format!("保存しました: {}", path.display());
            assert_eq!(notice.done, done, "困ることは、警告の側だけに出す");
            notice.warning
        };
        let warning = save("a.dxf").expect("DXF では失われるものがある");
        assert!(warning.starts_with("注意: "), "{warning}");
        assert!(warning.contains("作図線"), "{warning}");
        assert!(warning.contains("まとまり（グループ）1 個"), "{warning}");
        assert_eq!(save("a.ymc"), None, "ネイティブ形式は無損失");
    }

    const HATCH: &str = "0\nHATCH\n8\n0\n";
    const LINE: &str = "0\nLINE\n8\n0\n10\n0\n20\n0\n11\n1\n21\n0\n";

    /// `entities` だけの DXF を書いて開き、図面と案内を返す。
    fn open_dxf(entities: &str) -> (Document, Notice) {
        open_dxf_sections(&[("ENTITIES", entities)])
    }

    /// セクション（名前と中身）を並べた DXF を書いて開き、図面と案内を返す。
    fn open_dxf_sections(sections: &[(&str, &str)]) -> (Document, Notice) {
        let dir = crate::test_util::TempDir::new("open_dxf");
        let path = dir.join("a.dxf");
        let section = |(name, body)| format!("0\nSECTION\n2\n{name}\n{body}0\nENDSEC\n");
        let sections: String = sections.iter().copied().map(section).collect();
        std::fs::write(&path, sections + "0\nEOF\n").unwrap();
        let (doc, _, notice) = load(&path).expect("開ける");
        let opened = format!("開きました: {}", path.display());
        assert!(notice.done.starts_with(&opened), "{notice:?}");
        (doc, notice)
    }

    /// DXF から読み込まなかったものと、上書きするとそれが消えることを、開いた時点で警告の側に出す
    /// （Issue #109）。
    #[test]
    fn opening_dxf_reports_read_warnings() {
        let (_, notice) = open_dxf(&format!("{LINE}{HATCH}"));
        let warning = notice.warning.expect("読み込まなかったものがある");
        assert_eq!(
            warning,
            "注意: 読み込めない種類の図形は飛ばしました: ハッチング 1 件"
        );
        assert_eq!(notice.done.lines().count(), 1, "同じことを 2 度言わない");

        // 何も出ない画面では、壊れたのかと思うので、そのことも言う。空のブロックを置いた図面も。
        let blocks = format!("0\nBLOCK\n2\nLABEL\n{HATCH}0\nENDBLK\n");
        let labels = "0\nINSERT\n8\n0\n2\nLABEL\n10\n0\n20\n0\n".repeat(2);
        let first = "注意: ymcad で表示できる図形がありませんでした\n";
        for (entities, count) in [(HATCH, 0), (labels.as_str(), 2)] {
            let (doc, notice) = open_dxf_sections(&[("BLOCKS", &blocks), ("ENTITIES", entities)]);
            assert_eq!(doc.entities().len(), count, "前提");
            let warning = notice.warning.expect("警告");
            assert!(warning.starts_with(first), "{warning}");
        }
        let (_, notice) = open_dxf_sections(&[("BLOCKS", &blocks), ("ENTITIES", LINE)]);
        let warning = notice.warning.expect("ブロックのハッチングがある");
        assert!(!warning.contains("ありませんでした"), "{warning}");
    }

    /// 作図線は、図面の範囲には入らないが、画面には出る。
    #[test]
    fn construction_lines_are_something_to_see() {
        use cad_core::command::AddEntities;
        use cad_core::geom::{Point2, Vec2, Xline};
        use cad_core::{Entity, Geometry, LayerId};

        let mut doc = Document::new();
        assert!(shows_nothing(&doc));
        let line = Xline::new(Point2::ORIGIN, Vec2::new(1.0, 1.0)).expect("作図線");
        let line = Entity::new(Geometry::Xline(line), LayerId::ZERO);
        doc.apply(Box::new(AddEntities::one("XLINE", line)))
            .unwrap();
        assert!(!shows_nothing(&doc));
    }

    /// 上書きすると何が消えるかは、当てはまるほうだけを言う。
    #[test]
    fn the_advice_names_only_what_would_be_lost() {
        let thick = format!("{LINE}39\n5\n");
        for (entities, lost) in [
            (format!("{LINE}{HATCH}"), "読み込まなかったもの"),
            (thick.clone(), "表せない見た目"),
            (
                format!("{thick}{HATCH}"),
                "読み込まなかったものと表せない見た目",
            ),
        ] {
            let (_, notice) = open_dxf(&entities);
            let fix = format!(
                "上書きすると、{lost}は、元のファイルから消えます。\
                 ymcad の図面として残すなら .ymc で保存してください（Ctrl+Shift+S）"
            );
            assert_eq!(notice.fix, Some(fix));
        }
        let ellipse = "0\nELLIPSE\n8\n0\n10\n0\n20\n0\n11\n9\n21\n0\n40\n0.5\n";
        for (entities, lost) in [
            (ellipse.to_owned(), "曲線はただの線になります。"),
            (
                format!("{ellipse}{HATCH}"),
                "読み込まなかったものは、元のファイルから消えます。曲線はただの線になります。",
            ),
        ] {
            let (_, notice) = open_dxf(&entities);
            let fix = format!(
                "上書きすると、{lost}元の DXF を残すなら .ymc で保存してください（Ctrl+Shift+S）"
            );
            assert_eq!(notice.fix, Some(fix));
        }
    }

    /// 非表示・凍結のレイヤの図形は、見えないだけであることと、出し方を言う。半分以上が見えないなら、
    /// 警告の色で言う。
    #[test]
    fn shapes_on_hidden_layers_are_mentioned() {
        let layer = |name, flags, color| format!("0\nLAYER\n2\n{name}\n70\n{flags}\n62\n{color}\n");
        let tables = layer("FROZEN", 1, 7) + &layer("OFF", 0, -7) + &layer("SHOWN", 0, 7);
        let on = |name| LINE.replace("8\n0\n", &format!("8\n{name}\n"));
        let hidden = on("FROZEN").repeat(2) + &on("OFF");
        let open = |hidden: &str, shown: usize| {
            let shapes = on("SHOWN").repeat(shown) + hidden;
            let (_, notice) = open_dxf_sections(&[("TABLES", &tables), ("ENTITIES", &shapes)]);
            (notice.done, notice.warning)
        };
        let said = "非表示のレイヤに図形が 3 個あります。\
                    出すには、レイヤパネル（LAYER）で、そのレイヤのチェックを入れてください";
        let (done, warning) = open(&hidden, 4);
        assert!(done.lines().any(|line| line.trim() == said), "{done}");
        assert_eq!(warning, None);
        let (done, warning) = open(&hidden, 3);
        assert_eq!(warning, Some(format!("注意: {said}")), "ちょうど半分");
        assert!(!done.contains("非表示"), "{done}");
        let (done, warning) = open("", 1);
        assert!(!done.contains("非表示"), "{done}");
        assert_eq!(warning, None);
    }

    /// ブロックの中の、非表示のレイヤの図形も言う。全部隠れた配置は図形として、一部だけなら中身を数え、
    /// 二重には言わない。何も描かないブロックの配置は数えない。
    #[test]
    fn hidden_shapes_inside_blocks_are_mentioned() {
        let layer = |name, color| format!("0\nLAYER\n2\n{name}\n70\n0\n62\n{color}\n");
        let tables = layer("OFF", -7) + &layer("SHOWN", 7);
        let on = |name| LINE.replace("8\n0\n", &format!("8\n{name}\n"));
        let block = |name, body: &str| format!("0\nBLOCK\n2\n{name}\n{body}0\nENDBLK\n");
        let blocks = block("ALL", &on("OFF").repeat(3))
            + &block("PART", &(on("OFF").repeat(2) + &on("SHOWN").repeat(3)))
            + &block("LABEL", HATCH);
        let insert = |name| format!("0\nINSERT\n8\nSHOWN\n2\n{name}\n10\n0\n20\n0\n");
        let open = |entities: String| {
            let sections = [
                ("TABLES", tables.as_str()),
                ("BLOCKS", &blocks),
                ("ENTITIES", &entities),
            ];
            let (_, notice) = open_dxf_sections(&sections);
            let lines = |text: &str| -> Vec<String> {
                let about_hidden = text.lines().filter(|line| line.contains("非表示"));
                let text = about_hidden.map(|line| line.trim().trim_start_matches("注意: "));
                text.map(str::to_owned).collect()
            };
            let warning = notice.warning.unwrap_or_default();
            (lines(&notice.done), lines(&warning))
        };
        let how = "出すには、レイヤパネル（LAYER）で、そのレイヤのチェックを入れてください";
        let entire = |n| format!("非表示のレイヤに図形が {n} 個あります。{how}");
        let inside =
            |n| format!("コンポーネントの中に、非表示のレイヤの図形が {n} 個あります。{how}");
        let also = |n| format!("コンポーネントの中にも、非表示のレイヤの図形が {n} 個あります");
        let none = Vec::<String>::new;

        // 全部隠れた図面。空のブロックの配置があっても、薄まらない。
        let (done, warning) = open(insert("ALL").repeat(2) + &insert("LABEL").repeat(9));
        assert_eq!((done, warning), (none(), vec![entire(2)]));
        // 一部だけ隠れた配置。2 つ置けば、中身も 2 倍。
        let (done, warning) = open(insert("PART").repeat(2));
        assert_eq!((done, warning), (vec![inside(4)], none()));
        // 両方。見えない 5 本は、見えている 7 本より少ない。
        let (done, warning) = open(insert("ALL") + &insert("PART") + &on("SHOWN").repeat(4));
        assert_eq!((done, warning), (vec![entire(1), also(2)], none()));
        let (done, warning) = open(insert("LABEL") + &on("SHOWN"));
        assert_eq!((done, warning), (none(), none()));
    }

    /// 失うものの無い DXF でも、交換用である旨は案内する。ネイティブ形式では出さない。
    #[test]
    fn opening_dxf_without_warnings_still_notes_the_exchange_format() {
        let (doc, notice) = open_dxf(LINE);
        assert_eq!((&notice.warning, &notice.fix), (&None, &None));
        assert!(notice.done.contains("交換用"), "{notice:?}");
        assert!(notice.done.contains(".ymc"), "{notice:?}");

        let dir = crate::test_util::TempDir::new("open_ymc");
        let path = dir.join("line.ymc");
        native::write::write_to_file(&doc, &path).unwrap();
        let (_, _, notice) = load(&path).expect("開ける");
        let opened = format!("開きました: {}", path.display());
        assert_eq!(notice, Notice::new(opened));
    }

    // ---- ファイルダイアログ（Issue #98） --------------------------------

    fn ops_with_fake() -> (FileOps, crate::file_dialog::FakeDialogs) {
        let fake = crate::file_dialog::FakeDialogs::default();
        (FileOps::with_backend(Box::new(fake.clone())), fake)
    }

    /// 開くはダイアログを頼むだけでブロックせず、結果が届くまで待つ。その間は別の操作を受け付けない。
    #[test]
    fn open_waits_for_the_dialog_without_blocking() {
        let ctx = egui::Context::default();
        let dir = crate::test_util::TempDir::new("fileops_open");
        let path = dir.join("a.ymc");
        native::write::write_to_file(&Document::new(), &path).expect("書ける");

        let (mut ops, fake) = ops_with_fake();
        let mut doc = Document::new();
        assert_eq!(
            ops.request(FileAction::Open, &mut doc, None),
            FileOutcome::Nothing
        );
        assert!(ops.is_choosing_file() && ops.is_modal(), "待っている");
        assert!(fake.opened().is_empty(), "開くのはフレームの最後（launch）");

        ops.launch(None, &ctx);
        ops.launch(None, &ctx);
        assert_eq!(fake.opened(), vec![DialogRequest::Open], "1 回だけ開く");
        assert_eq!(
            ops.poll(&mut doc, None),
            FileOutcome::Nothing,
            "まだ結果が無い"
        );

        assert_eq!(
            ops.request(FileAction::New, &mut doc, None),
            FileOutcome::Nothing,
            "待っている間は新規作成しない"
        );
        assert_eq!(
            ops.request(FileAction::Quit, &mut doc, None),
            FileOutcome::Nothing
        );
        ops.launch(None, &ctx);
        assert_eq!(fake.opened().len(), 1, "二重に開かない");

        assert!(fake.reply(DialogReply::Picked(path.clone())));
        assert!(matches!(ops.poll(&mut doc, None), FileOutcome::Opened(_)));
        assert!(!ops.is_modal());
        assert_eq!(doc.path(), Some(path.as_path()));
    }

    /// ダイアログのスレッドが結果を送らずに終わったら、待ち続けずに失敗を伝える。
    #[test]
    fn a_dialog_that_never_replies_is_reported_as_a_failure() {
        let (mut ops, fake) = ops_with_fake();
        let mut doc = Document::new();
        ops.request(FileAction::SaveAs, &mut doc, None);
        ops.launch(None, &egui::Context::default());
        fake.drop_all();
        let FileOutcome::Failed(msg) = ops.poll(&mut doc, None) else {
            panic!("失敗として伝える");
        };
        assert!(!ops.is_modal(), "待つのをやめる");
        // portal・zenity が無いせいではないので、zenity の入れ方を案内しない（Issue #102）。
        assert_eq!(
            msg,
            "「名前を付けて保存」のダイアログが結果を返さずに終わりました。もう一度お試しください"
        );
    }

    /// 名前を付けて保存は、保存先があれば、その場所と名前から始める（形式も引き継ぐ）。
    /// 上書きすると消えるものがあれば、別の名前から始める。
    #[test]
    fn save_as_suggests_the_current_file_name() {
        let dir = crate::test_util::TempDir::new("suggest");
        let (mut ops, fake) = ops_with_fake();
        let mut doc = Document::new();
        ops.request(FileAction::Save, &mut doc, None);
        ops.launch(None, &egui::Context::default());
        let suggested = |path: PathBuf| DialogRequest::Save { suggested: path };
        assert_eq!(
            fake.opened(),
            [suggested("drawing.ymc".into())],
            "保存先の無い上書き保存は名前を付けて保存になる"
        );
        assert!(fake.reply(DialogReply::Cancelled));
        assert_eq!(ops.poll(&mut doc, None), FileOutcome::Nothing);

        for (name, missing, start) in [
            ("図面.dxf", Missing::default(), "図面.dxf"),
            ("図面.dxf", Gone::Unknown.into(), "図面.ymc"),
            ("図面.ymc", Missing::default(), "図面.ymc"),
            ("図面.dxf", Gone::Unknown.into(), "図面-2.ymc"),
            (
                "前の版 2026.12.24",
                Missing::default(),
                "前の版 2026.12.24.ymc",
            ),
        ] {
            let path = dir.join(name);
            std::fs::write(&path, "x").expect("書ける");
            // 別の所で変わっていても、名前は変えない（調べない）。
            ops.baseline = Baseline {
                modified: None,
                missing,
            };
            doc.mark_saved(Some(path));
            ops.request(FileAction::SaveAs, &mut doc, None);
            ops.launch(None, &egui::Context::default());
            assert_eq!(fake.opened().last(), Some(&suggested(dir.join(start))));
            assert!(fake.reply(DialogReply::Cancelled));
            assert_eq!(ops.poll(&mut doc, None), FileOutcome::Nothing);
        }
    }
}
