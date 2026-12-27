//! 文字を置く `TEXT` と、置いた文字を直す `TEXTEDIT`（Issue #10、ADR-0058）。
//!
//! ツールは「どこに・どんな大きさで置くか」までを決め、文字を打つ間は [`TextEntry`] を持つ。
//! 打つ画面（`text_editor.rs`）は `Session::text_entry_mut` でこれを直に書き換える。
//! ツールの中に持つので、別のコマンドを始めた・図面を閉じたときも、ほかの描きかけ（POLYLINE）と
//! 同じ [`Tool::keep_on_cancel`] で図面に残る。

use cad_core::command::{AddEntities, ReplaceGeometries};
use cad_core::geom::tolerance::{is_zero_len, wrap_signed};
use cad_core::geom::{Line, Point2, Polyline, Vec2};
use cad_core::text::{HAlign, TextAlign, VAlign};
use cad_core::{Command, Entity, EntityId, Geometry, Text};

use super::{StepInput, StepOutcome, Tool, ToolCtx, ToolSettings};
use crate::cmdline::coord;
use crate::properties::{fmt_compact, fmt_short, fmt_trimmed};
use crate::properties_edit::{display_deg, reason};

/// 位置を聞いている間、カーソルの所に出す見本。
const SAMPLE: &str = "あいう ABC";
/// 高さを決めたことが無いときの、最初の文字の画面での高さ [px]。
const FIRST_HEIGHT_PX: f64 = 16.0;

/// 位置待ちのドラッグを枠とみなす、いちばん狭い幅（文字の高さに対する割合）。
const MIN_BOX_WIDTH: f64 = 3.0;

/// 揃えの 9 通り。打つ言葉と、見せる名前（`J` のオプションと、入力欄の上の 9 マスの順）。
pub const ALIGNS: [(&str, &str, TextAlign); 9] = {
    use HAlign::{Center, Left, Right};
    use VAlign::{Baseline, Middle, Top};
    const fn a(h: HAlign, v: VAlign) -> TextAlign {
        TextAlign { h, v }
    }
    [
        ("TL", "左上", a(Left, Top)),
        ("TC", "上", a(Center, Top)),
        ("TR", "右上", a(Right, Top)),
        ("ML", "左中", a(Left, Middle)),
        ("MC", "中央", a(Center, Middle)),
        ("MR", "右中", a(Right, Middle)),
        ("BL", "左下", a(Left, Baseline)),
        ("BC", "下", a(Center, Baseline)),
        ("BR", "右下", a(Right, Baseline)),
    ]
};

/// 揃えの打つ言葉と名前。
#[must_use]
pub fn align_name(align: TextAlign) -> (&'static str, &'static str) {
    ALIGNS
        .iter()
        .find(|(_, _, a)| *a == align)
        .map_or(("BL", "左下"), |(key, name, _)| (key, name))
}

/// 打つ言葉（`MC`）から揃えを引く。
#[must_use]
pub fn align_of(key: &str) -> Option<TextAlign> {
    ALIGNS
        .iter()
        .find(|(k, _, _)| *k == key)
        .map(|(_, _, align)| *align)
}

/// 次に置く文字の設定。前に置いた文字のものを覚える。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TextSettings {
    /// 利用者が決めた高さ。`None` は自動（[`ToolCtx::first_text_height`]）。
    pub height: Option<f64>,
    /// 行の向き \[rad\]。
    pub rotation: f64,
    /// 揃え。
    pub align: TextAlign,
    /// 折り返しの幅。`None` は折り返さない。同じ図面の中だけで使う（大きさの違う図面では合わない）。
    pub wrap_width: Option<f64>,
}

impl TextSettings {
    /// この設定の、`position` に置く文字。
    fn text(&self, position: Point2, ctx: &ToolCtx<'_>, content: &str) -> Text {
        Text {
            rotation: self.rotation,
            align: self.align,
            wrap_width: self.wrap_width,
            ..Text::new(
                position,
                self.height.unwrap_or(ctx.first_text_height),
                content,
            )
        }
    }

    /// この設定で打ち始めた `entry` を、`text` として置いた後の設定。
    ///
    /// 欄で変えた値だけを覚える。自動で決めた高さまで覚えると大きさの違う図面で点にしか見えず、
    /// ドラッグの枠で決めた幅まで覚えると、次の文字が 1 文字ずつ折り返される。
    fn after(&self, entry: &TextEntry, text: &Text) -> Self {
        let has_new_height = text.height.total_cmp(&entry.first_height).is_ne();
        let has_new_width = entry.keeps_width || text.wrap_width != entry.first_width;
        Self {
            height: has_new_height.then_some(text.height).or(self.height),
            rotation: text.rotation,
            align: if entry.has_picked_align {
                text.align
            } else {
                self.align
            },
            wrap_width: if has_new_width {
                text.wrap_width
            } else {
                self.wrap_width
            },
        }
    }
}

/// 高さを決めたことが無いときに使う高さ。いまの表示で [`FIRST_HEIGHT_PX`] くらいに見える、切りのよい値。
///
/// 決まった値にすると、大きな図面では点にしか見えず、小さな図面では画面からはみ出す。
/// `px_len` … 画面の 1px に当たる図面の長さ。
#[must_use]
pub fn first_height(px_len: f64) -> f64 {
    const STEPS: [f64; 9] = [1.0, 1.5, 2.0, 2.5, 3.0, 4.0, 5.0, 7.0, 10.0];
    round_near(px_len * FIRST_HEIGHT_PX, &STEPS)
}

/// `want` にいちばん近い（比で比べる）、`steps` の 10 のべき乗倍。
#[must_use]
pub fn round_near(want: f64, steps: &[f64]) -> f64 {
    if !want.is_finite() || want <= 0.0 {
        return 1.0;
    }
    let digits = want.log10().floor();
    let round = |step: &f64| {
        // 小さい側は割る。`1.5 * 0.1` は 0.15 からわずかにずれ、画面に出る値が汚くなる。
        if digits < 0.0 {
            step / 10_f64.powf(-digits)
        } else {
            step * 10_f64.powf(digits)
        }
    };
    let off = |value: f64| (value / want).ln().abs();
    steps
        .iter()
        .map(round)
        .min_by(|a, b| off(*a).total_cmp(&off(*b)))
        .unwrap_or(want)
}

/// 打っている途中の文字。
#[derive(Clone, Debug, PartialEq)]
pub struct TextEntry {
    /// いまの形。`content` は入力欄の中身そのもので、**変換中の未確定の文字も入る**（ADR-0002）。
    /// 画面に出すのに使う。図面に入れるのは [`Self::outcome`] / [`Self::kept`] の返すもの。
    pub text: Text,
    /// 直そうとしている文字と、その元の形。新しく置くときは `None`。
    original: Option<(EntityId, Text)>,
    /// コンポーネントの式で決まる値があるので、中身のほかは変えさせない。
    pub is_bound: bool,
    /// 続けて置いている、2 つ目からの文字か。
    is_next: bool,
    /// 変換中か。
    composing: bool,
    /// 変換中の文字が入る前の中身。
    settled: String,
    /// 打ち始めたときの高さ。
    first_height: f64,
    /// 打ち始めたときの折り返しの幅。
    first_width: Option<f64>,
    /// 打ち始めたときの幅を、次の文字にも使うか（`W` の枠で決めた）。
    keeps_width: bool,
    /// 欄で揃えを選んだか。
    has_picked_align: bool,
    /// 1 行目を動かさないときの、1 行目のベースラインの左端（クリックした所）。
    ///
    /// 既定の左下は最後の行が基準なので、そのままでは改行するたびに、打った行が上へずれる。
    first_line: Option<Point2>,
    /// いまの形から求めたもの。長い文字では毎フレーム求め直すと重い。
    measured: Option<Box<Measured>>,
}

/// 形から求めたもの。
#[derive(Clone, Debug, PartialEq)]
struct Measured {
    /// 求めたときの形。
    text: Text,
    frame: [Point2; 4],
    problem: Option<String>,
}

/// 打ち終えた結果。
#[derive(Debug)]
enum Outcome {
    /// 中身が無い。
    Blank,
    /// 直したが、元と同じ。
    Same,
    /// 図面に入れる形。
    Ready(Text),
    /// 図形として成り立たない。理由。
    Invalid(String),
}

impl TextEntry {
    /// 新しく置く文字を打ち始める。
    fn new(text: Text) -> Self {
        let keeps_first_line = text.align == TextAlign::default();
        let mut entry = Self {
            first_line: keeps_first_line.then_some(text.position),
            ..Self::of(text)
        };
        entry.measure();
        entry
    }

    fn of(text: Text) -> Self {
        Self {
            settled: text.content.clone(),
            first_height: text.height,
            first_width: text.wrap_width,
            keeps_width: false,
            has_picked_align: false,
            text,
            original: None,
            is_bound: false,
            is_next: false,
            composing: false,
            first_line: None,
            measured: None,
        }
    }

    /// 図面の文字を直し始める。
    fn editing(id: EntityId, text: &Text, ctx: &ToolCtx<'_>) -> Self {
        let mut entry = Self {
            original: Some((id, text.clone())),
            is_bound: ctx.editing.is_some_and(|e| e.is_bound(ctx.doc, id)),
            ..Self::of(text.clone())
        };
        entry.measure();
        entry
    }

    /// 揃えを選んだ。クリックした所を、選んだ側の基準点にする。
    pub fn pick_align(&mut self, align: TextAlign) {
        self.text.align = align;
        self.has_picked_align = true;
        if let Some(clicked) = self.first_line.take() {
            self.text.position = clicked;
        }
    }

    /// 1 行目が動かないように、`text` の位置を決める（[`Self::first_line`]）。
    fn hold_first_line(&self, text: &mut Text) {
        if let Some(clicked) = self.first_line {
            let up = Vec2::from_angle(text.rotation).perp();
            let rise = text.layout().lines[0].origin.y;
            // 桁があふれる高さを打った。置けないので断るが、直せるまで画面には出ている。
            let rise = if rise.is_finite() { rise } else { 0.0 };
            text.position = clicked - up * rise;
        }
    }

    /// 形が変わっていれば、求め直す。
    fn measure(&mut self) {
        if self.measured.as_ref().is_some_and(|m| m.text == self.text) {
            return;
        }
        let mut text = self.text.clone();
        self.hold_first_line(&mut text);
        self.text.position = text.position;
        let problem = match self.outcome() {
            Outcome::Invalid(why) => Some(why),
            _ => None,
        };
        self.measured = Some(Box::new(Measured {
            frame: text.frame(),
            text,
            problem,
        }));
    }

    /// 文字の枠（[`Text::frame`]）。
    #[must_use]
    pub fn frame(&self) -> [Point2; 4] {
        self.measured
            .as_ref()
            .map_or_else(|| self.text.frame(), |m| m.frame)
    }

    /// 直している文字。打っている間は、図面にある元の形を描かない（重なって読めない）。
    #[must_use]
    pub fn target(&self) -> Option<EntityId> {
        self.original.as_ref().map(|(id, _)| *id)
    }

    /// 変換中か。変換中は、打ち終えたことにしない（ADR-0002）。
    #[must_use]
    pub fn is_composing(&self) -> bool {
        self.composing
    }

    /// 入力欄を描く前に、変換中かを伝える。
    pub fn set_composing(&mut self, composing: bool) {
        self.composing = composing;
    }

    /// 入力欄を描いた後に、変換中でなければ、いまの中身を「確定した文字」として控える。
    pub fn settle(&mut self) {
        if !self.composing && self.settled != self.text.content {
            self.settled.clone_from(&self.text.content);
            self.measured = None;
        }
        self.measure();
    }

    /// 変換の続きがもう届かなくなった（ほかの入力欄へ移った・終了する）。打った文字が黙って消えない
    /// ように、未確定の文字を見えているとおりに残す。
    pub fn adopt_preedit(&mut self) {
        self.composing = false;
        self.settle();
    }

    /// 見える文字が無いか。
    #[must_use]
    pub fn is_blank(&self) -> bool {
        self.settled.trim().is_empty()
    }

    /// 捨てると失うものがあるか（打った文字か、直した値）。
    #[must_use]
    pub fn is_worth_keeping(&self) -> bool {
        matches!(self.outcome(), Outcome::Ready(_) | Outcome::Invalid(_))
    }

    fn outcome(&self) -> Outcome {
        let mut text = Text {
            content: self.settled.clone(),
            ..self.text.clone()
        };
        let is_same = |text: &Text| self.original.as_ref().is_some_and(|(_, old)| old == text);
        if is_same(&text) {
            return Outcome::Same;
        }
        if self.is_blank() {
            return Outcome::Blank;
        }
        // 見えない末尾の改行を残すと、行が 1 つ多い分だけ文字がずれて置かれる。
        text.content.truncate(text.content.trim_end().len());
        self.hold_first_line(&mut text);
        if is_same(&text) {
            return Outcome::Same;
        }
        match text.validate() {
            Ok(()) => Outcome::Ready(text),
            Err(e) => Outcome::Invalid(reason(&e)),
        }
    }

    /// 続けて置いている文字の中身が、コマンドの名前と同じなら、その正式な名前。次のコマンドを始めるつもりで
    /// 打ったのかもしれない。
    #[must_use]
    pub fn command_lookalike(&self) -> Option<&'static str> {
        let is_candidate = self.is_next && !self.composing;
        let command = super::lookup(&self.settled).filter(|_| is_candidate)?;
        Some(command.name)
    }

    /// いまの形では置けない理由。空の間は `None`（まだ打っていないだけ）。
    #[must_use]
    pub fn problem(&self) -> Option<&str> {
        self.measured.as_ref()?.problem.as_deref()
    }

    /// 途中でやめても図面に残す分（確定した文字だけ）。
    fn kept(&self, ctx: &ToolCtx<'_>) -> Option<(Box<dyn Command>, String)> {
        let Outcome::Ready(text) = self.outcome() else {
            return None;
        };
        Some(match self.target() {
            None => (
                adding(text, ctx),
                "打ちかけの文字を図面に置きました（Ctrl+Z で消せます）".to_owned(),
            ),
            Some(id) => (
                replacing(id, text),
                "打ちかけの文字で直しました（Ctrl+Z で戻せます）".to_owned(),
            ),
        })
    }
}

fn adding(text: Text, ctx: &ToolCtx<'_>) -> Box<dyn Command> {
    let entity = Entity::new(Geometry::Text(text), ctx.layer);
    Box::new(AddEntities::one("TEXT", entity))
}

fn replacing(id: EntityId, text: Text) -> Box<dyn Command> {
    Box::new(ReplaceGeometries::one("TEXTEDIT", id, Geometry::Text(text)))
}

// ---------------------------------------------------------------------------
// TEXT
// ---------------------------------------------------------------------------

/// 文字を置く。位置をクリックして打つのを、`Enter` で終えるまで繰り返す。
#[derive(Clone, Debug, Default)]
pub struct TextTool {
    stage: Stage,
    /// 直前に置いた文字の位置。`@` の基準。
    last: Option<Point2>,
    /// 位置を決める前に打った文字。次に開く欄に入れておく。
    typed_ahead: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
enum Stage {
    /// 位置待ち。
    #[default]
    Place,
    /// 高さ待ち。数値か、2 点の 1 点目。
    Height,
    HeightTo(Point2),
    /// 角度待ち。数値か、2 点の 1 点目。
    Angle,
    AngleTo(Point2),
    /// 揃え待ち。
    Align,
    /// 折り返しの幅待ち。数値か、枠の 1 つ目の角。
    Wrap,
    WrapTo(Point2),
    /// 位置待ちからのドラッグの枠。押した所。その文字だけに使う。
    Box(Point2),
    /// 打っている。
    Typing(Box<TextEntry>),
}

/// 対角 `a`・`b` の枠を、`rotation` の向きに置いたもの。
#[derive(Clone, Copy, Debug)]
struct WrapBox {
    /// 左上の角。
    top_left: Point2,
    along: Vec2,
    down: Vec2,
}

impl WrapBox {
    fn new(a: Point2, b: Point2, rotation: f64) -> Self {
        let dir = Vec2::from_angle(rotation);
        let up = dir.perp();
        let (x, y) = ((b - a).dot(dir), (b - a).dot(up));
        Self {
            top_left: a + dir * x.min(0.0) + up * y.max(0.0),
            along: dir * x.abs(),
            down: up * -y.abs(),
        }
    }

    fn width(self) -> f64 {
        self.along.len()
    }

    /// 位置待ちのドラッグを、枠とみなす幅か。狭い枠では 1 文字ずつ折り返されて読めない。
    fn is_wide_enough(self, ctx: &ToolCtx<'_>) -> bool {
        let height = ctx.settings.text.height.unwrap_or(ctx.first_text_height);
        self.width() >= height * MIN_BOX_WIDTH
    }

    /// 枠の上の辺で、横の揃えに合う点。
    fn anchor(self, h: HAlign) -> Point2 {
        self.top_left
            + self.along
                * match h {
                    HAlign::Left => 0.0,
                    HAlign::Center => 0.5,
                    HAlign::Right => 1.0,
                }
    }

    fn outline(self) -> Geometry {
        let top_right = self.top_left + self.along;
        let corners = [
            self.top_left,
            top_right,
            top_right + self.down,
            self.top_left + self.down,
        ];
        Geometry::Polyline(Polyline::new(corners.to_vec(), true))
    }
}

impl TextTool {
    /// 設定を変えて、位置待ちへ戻る。
    fn set(&mut self, ctx: &ToolCtx<'_>, change: impl FnOnce(&mut TextSettings)) -> StepOutcome {
        self.stage = Stage::Place;
        let mut settings = ctx.settings;
        change(&mut settings.text);
        StepOutcome::Setting(settings)
    }

    fn set_height(&mut self, height: f64, ctx: &ToolCtx<'_>) -> StepOutcome {
        if !height.is_finite() || height <= 0.0 || is_zero_len(height) {
            return StepOutcome::Reject("高さには 0 より大きい値を指定してください".to_owned());
        }
        self.set(ctx, |s| s.height = Some(height))
    }

    fn set_wrap(&mut self, width: f64, ctx: &ToolCtx<'_>) -> StepOutcome {
        if !width.is_finite() || width < 0.0 {
            return StepOutcome::Reject(
                "折り返しの幅には 0 以上の値を指定してください（0 で折り返さない）".to_owned(),
            );
        }
        self.set(ctx, |s| {
            s.wrap_width = Some(width).filter(|w| !is_zero_len(*w));
        })
    }

    /// 位置待ちで打った言葉。オプションでなければ、置く文字として次の欄へ引き継ぐ。
    fn option(&mut self, word: String) -> StepOutcome {
        self.stage = match coord::normalize_ascii(&word).trim().to_uppercase().as_str() {
            "H" => Stage::Height,
            "R" => Stage::Angle,
            "J" => Stage::Align,
            "W" => Stage::Wrap,
            _ => {
                self.typed_ahead = Some(word);
                Stage::Place
            }
        };
        StepOutcome::Continue
    }

    /// `p` をクリックした。
    fn open_at(&mut self, p: Point2, ctx: &ToolCtx<'_>) -> StepOutcome {
        let content = self.typed_ahead.as_deref().unwrap_or_default();
        let text = ctx.settings.text.text(p, ctx, content);
        self.open(text)
    }

    /// `text` の所に、入力欄を開く。
    fn open(&mut self, text: Text) -> StepOutcome {
        self.typed_ahead = None;
        let entry = TextEntry {
            is_next: self.last.is_some(),
            ..TextEntry::new(text)
        };
        self.stage = Stage::Typing(Box::new(entry));
        StepOutcome::Continue
    }

    /// 打ち終えた。空なら何も置かずに、次の位置を待つ。
    fn finish_typing(&mut self, ctx: &ToolCtx<'_>) -> StepOutcome {
        let Stage::Typing(entry) = &self.stage else {
            return StepOutcome::Continue;
        };
        match entry.outcome() {
            Outcome::Ready(text) => {
                let settings = ToolSettings {
                    text: ctx.settings.text.after(entry, &text),
                    ..ctx.settings
                };
                self.last = Some(entry.first_line.unwrap_or(text.position));
                self.stage = Stage::Place;
                StepOutcome::ApplyAndRemember(adding(text, ctx), settings)
            }
            Outcome::Invalid(why) => StepOutcome::Reject(why),
            Outcome::Blank | Outcome::Same => {
                self.stage = Stage::Place;
                StepOutcome::Continue
            }
        }
    }
}

impl Tool for TextTool {
    fn name(&self) -> &'static str {
        "TEXT"
    }

    fn prompt(&self) -> String {
        self.prompt_with(&ToolSettings::default())
    }

    fn prompt_with(&self, settings: &ToolSettings) -> String {
        let height = settings.text.height.map_or("自動".to_owned(), fmt_compact);
        let angle = fmt_short(display_deg(settings.text.rotation));
        let align = align_name(settings.text.align).1;
        let wrap = settings
            .text
            .wrap_width
            .map_or("なし".to_owned(), fmt_compact);
        match &self.stage {
            Stage::Place if self.typed_ahead.is_some() => format!(
                "打った文字の位置を指定 [高さ(H)={height}/角度(R)={angle}/揃え(J)={align}/折り返しの幅(W)={wrap}]:"
            ),
            Stage::Place if self.last.is_some() => format!(
                "次の文字の位置を指定 [高さ(H)={height}/角度(R)={angle}/揃え(J)={align}/折り返しの幅(W)={wrap}/元に戻す(U)] <Enter で終了>:"
            ),
            Stage::Place => format!(
                "文字の位置を指定 [高さ(H)={height}/角度(R)={angle}/揃え(J)={align}/折り返しの幅(W)={wrap}] <Enter で終了>:"
            ),
            Stage::Height => format!(
                "文字の高さか、高さを測る 1 点目を指定 <Enter で {height} のまま>:"
            ),
            Stage::HeightTo(_) => "文字の高さを指定 (測る 2 点目をクリック):".to_owned(),
            Stage::Angle => format!(
                "文字の角度か、向きを決める 1 点目を指定 <Enter で {angle} のまま>:"
            ),
            Stage::AngleTo(_) => "文字の角度を指定 (向きを決める 2 点目をクリック):".to_owned(),
            Stage::Align => format!(
                "基準点は文字のどちら側? [左上(TL)/上(TC)/右上(TR)/左中(ML)/中央(MC)/右中(MR)/左下(BL)/下(BC)/右下(BR)] <Enter で {align} のまま>:"
            ),
            Stage::Wrap => format!(
                "折り返しの幅か、枠の 1 つ目の角を指定 (0 で折り返さない) <Enter で {wrap} のまま>:"
            ),
            Stage::WrapTo(_) | Stage::Box(_) => "折り返しの幅を指定 (枠のもう一方の角をクリック):".to_owned(),
            Stage::Typing(_) => "文字を入力 <Enter で確定>:".to_owned(),
        }
    }

    fn last_point(&self) -> Option<Point2> {
        match self.stage {
            Stage::HeightTo(p) | Stage::AngleTo(p) | Stage::WrapTo(p) | Stage::Box(p) => Some(p),
            _ => self.last,
        }
    }

    /// 位置は、前の文字からの向きでは決めない。部屋の名前を次々に置くときに、直交で前の文字の
    /// 真横にしか置けなくなる。枠の対角も同じ（RECTANGLE と同じ）。
    fn tracking_base(&self) -> Option<Point2> {
        match self.stage {
            Stage::HeightTo(p) | Stage::AngleTo(p) => Some(p),
            _ => None,
        }
    }

    fn takes_point(&self) -> bool {
        self.stage != Stage::Align
    }

    fn click_confirms_typed(&self) -> bool {
        matches!(
            self.stage,
            Stage::Height
                | Stage::HeightTo(_)
                | Stage::Angle
                | Stage::AngleTo(_)
                | Stage::Wrap
                | Stage::WrapTo(_)
                | Stage::Box(_)
        )
    }

    fn box_width(&self, from: Point2, to: Point2, ctx: &ToolCtx<'_>) -> Option<f64> {
        let frame = WrapBox::new(from, to, ctx.settings.text.rotation);
        let is_box = match self.stage {
            Stage::Place => frame.is_wide_enough(ctx),
            Stage::Wrap => true,
            _ => false,
        };
        is_box.then(|| frame.width())
    }

    fn start_box(&mut self, from: Point2) {
        self.stage = match self.stage {
            Stage::Place => Stage::Box(from),
            _ => Stage::WrapTo(from),
        };
    }

    fn keeps_words_as_typed(&self) -> bool {
        self.stage == Stage::Place
    }

    fn wants_raw_text(&self) -> bool {
        self.text_entry().is_some()
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        use StepInput::{Enter, Entity, Number, Point, SelectionReady, Word};
        let settings = ctx.settings.text;
        match (&mut self.stage, input) {
            (Stage::Typing(entry), Word(text)) => {
                entry.text.content = text;
                entry.settle();
                StepOutcome::Continue
            }
            (Stage::Typing(_), Enter | SelectionReady) => self.finish_typing(ctx),
            (Stage::Typing(_), _) => {
                StepOutcome::Reject("先に、打っている文字を確定してください".to_owned())
            }

            (Stage::Place, Point(p)) => self.open_at(p, ctx),
            (Stage::Place, Word(w)) => self.option(w),
            (Stage::Place, Enter | SelectionReady) if self.typed_ahead.is_some() => {
                StepOutcome::Reject("文字の位置をクリックしてください（Esc でやめる）".to_owned())
            }
            (Stage::Place, Enter | SelectionReady) => StepOutcome::Finish,
            (Stage::Place, Number(_)) => {
                StepOutcome::Reject(
                    "座標を指定してください (例: 100,50 / @100<45)。数字だけの文字は、位置を決めてから打ちます"
                        .to_owned(),
                )
            }

            (_, Enter | SelectionReady) => {
                self.stage = Stage::Place;
                StepOutcome::Continue
            }

            (Stage::Height | Stage::HeightTo(_), Number(h)) => self.set_height(h, ctx),
            (Stage::Height, Point(p)) => {
                self.stage = Stage::HeightTo(p);
                StepOutcome::Continue
            }
            (Stage::HeightTo(from), Point(p)) => {
                let height = from.dist(p);
                self.set_height(height, ctx)
            }

            (Stage::Angle | Stage::AngleTo(_), Number(deg)) if deg.is_finite() => {
                self.set(ctx, |s| s.rotation = wrap_signed(deg.to_radians()))
            }
            (Stage::Angle, Point(p)) => {
                self.stage = Stage::AngleTo(p);
                StepOutcome::Continue
            }
            (Stage::AngleTo(from), Point(p)) => {
                let Some(dir) = Line::new(*from, p).dir() else {
                    return StepOutcome::Reject("同じ点が指定されました".to_owned());
                };
                self.set(ctx, |s| s.rotation = wrap_signed(dir.angle()))
            }

            (Stage::Align, Word(w)) => match align_of(&w) {
                Some(align) => self.set(ctx, |s| s.align = align),
                None => StepOutcome::Reject(format!("不明なオプションです: {w}")),
            },
            (Stage::Align, _) => {
                StepOutcome::Reject("TL などのどれかを打って選んでください".to_owned())
            }

            (Stage::Wrap | Stage::WrapTo(_) | Stage::Box(_), Number(w)) => self.set_wrap(w, ctx),
            (Stage::Wrap, Point(p)) => {
                self.stage = Stage::WrapTo(p);
                StepOutcome::Continue
            }
            // 枠で場所も決まっているので、位置を聞き直さずに打ち始める。
            (stage @ (Stage::WrapTo(_) | Stage::Box(_)), Point(p)) => {
                let (from, keeps_width) = match stage {
                    Stage::Box(from) => (*from, false),
                    Stage::WrapTo(from) => (*from, true),
                    _ => return StepOutcome::Continue,
                };
                let frame = WrapBox::new(from, p, settings.rotation);
                if !keeps_width && !frame.is_wide_enough(ctx) {
                    return self.open_at(p, ctx);
                }
                if is_zero_len(frame.width()) {
                    return StepOutcome::Reject("枠の幅が 0 です".to_owned());
                }
                let h = settings.align.h;
                let content = self.typed_ahead.as_deref().unwrap_or_default();
                let mut text = settings.text(frame.anchor(h), ctx, content);
                text.align = TextAlign::new(h, VAlign::Top);
                text.wrap_width = Some(frame.width());
                let opened = self.open(text);
                if let Stage::Typing(entry) = &mut self.stage {
                    entry.keeps_width = keeps_width;
                }
                opened
            }

            (_, Entity { .. }) => {
                StepOutcome::Reject("図形ではなく点を指定してください".to_owned())
            }
            (_, Word(_) | Number(_)) => {
                StepOutcome::Reject("数値か点を指定してください".to_owned())
            }
        }
    }

    /// 位置と大きさの見当がつくように、これから置く文字の見本を出す。打っている間の形は、作図領域が
    /// 別に描く（カーソルが入力欄の上にあって、作図領域に無い間も消えないように）。
    fn preview(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Vec<Geometry> {
        let mut settings = ctx.settings.text;
        let typed = ctx.typed.filter(|v| *v > 0.0);
        let mut guide = None;
        let mut at = cursor;
        match self.stage {
            Stage::Place | Stage::Align => {}
            Stage::Height => settings.height = typed.or(settings.height),
            Stage::HeightTo(from) => {
                settings.height = typed.or(Some(from.dist(cursor)));
                guide = Some(Geometry::Line(Line::new(from, cursor)));
                at = from;
            }
            Stage::Angle => {
                settings.rotation = ctx.typed.map_or(settings.rotation, f64::to_radians);
            }
            Stage::AngleTo(from) => {
                let line = Line::new(from, cursor);
                let pointed = line.dir().map_or(settings.rotation, Vec2::angle);
                settings.rotation = ctx.typed.map_or(pointed, f64::to_radians);
                guide = Some(Geometry::Line(line));
                at = from;
            }
            Stage::Wrap => settings.wrap_width = None,
            Stage::Box(from)
                if !WrapBox::new(from, cursor, settings.rotation).is_wide_enough(ctx) => {}
            Stage::WrapTo(from) | Stage::Box(from) => {
                let frame = WrapBox::new(from, cursor, settings.rotation);
                return if is_zero_len(frame.width()) {
                    Vec::new()
                } else {
                    vec![frame.outline()]
                };
            }
            Stage::Typing(_) => return Vec::new(),
        }
        let content = self.typed_ahead.as_deref().unwrap_or(SAMPLE);
        let sample = settings.text(at, ctx, content);
        let sample = sample.validate().is_ok().then_some(Geometry::Text(sample));
        guide.into_iter().chain(sample).collect()
    }

    fn readout(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Option<String> {
        match self.stage {
            Stage::HeightTo(from) => Some(format!(
                "高さ {}",
                fmt_short(ctx.typed.unwrap_or(from.dist(cursor)))
            )),
            Stage::AngleTo(from) => {
                let pointed = Line::new(from, cursor)
                    .dir()
                    .map(|d| display_deg(d.angle()));
                let deg = ctx.typed.or(pointed)?;
                Some(format!("角度 {}°", fmt_trimmed(deg)))
            }
            Stage::WrapTo(from) | Stage::Box(from) => {
                let frame = WrapBox::new(from, cursor, ctx.settings.text.rotation);
                Some(format!("幅 {}", fmt_short(frame.width())))
            }
            _ => None,
        }
    }

    fn keep_on_cancel(&self, ctx: &ToolCtx<'_>) -> Option<(Box<dyn Command>, String)> {
        self.text_entry()?.kept(ctx)
    }

    fn note_on_cancel(&self) -> Option<&'static str> {
        let has_unplaced = self.typed_ahead.is_some();
        has_unplaced.then_some("位置を決めていなかったので、打った文字は置いていません")
    }

    fn text_entry(&self) -> Option<&TextEntry> {
        match &self.stage {
            Stage::Typing(entry) => Some(entry),
            _ => None,
        }
    }

    fn text_entry_mut(&mut self) -> Option<&mut TextEntry> {
        match &mut self.stage {
            Stage::Typing(entry) => Some(entry),
            _ => None,
        }
    }

    fn close_entry(&mut self) -> bool {
        self.stage = Stage::Place;
        true
    }
}

// ---------------------------------------------------------------------------
// TEXTEDIT
// ---------------------------------------------------------------------------

/// 図面の文字を直す。選んである文字があれば、すぐ打てる。
#[derive(Clone, Debug, Default)]
pub struct TextEditTool {
    entry: Option<TextEntry>,
}

impl TextEditTool {
    /// 中身を空にして確定したときの案内。
    const KEPT_AS_IS: &'static str =
        "中身が空なので、元の文字のままにしました（消すなら、選んで Delete）";
}

impl Tool for TextEditTool {
    fn name(&self) -> &'static str {
        "TEXTEDIT"
    }

    fn prompt(&self) -> String {
        if self.entry.is_some() {
            "直した文字を入力 <Enter で確定>:".to_owned()
        } else {
            "直す文字をクリック:".to_owned()
        }
    }

    fn held_entities(&self) -> Vec<EntityId> {
        self.entry.iter().filter_map(TextEntry::target).collect()
    }

    /// 打っている間のクリックは、確定に使う（点としては使わない）。
    fn takes_point(&self) -> bool {
        self.entry.is_some()
    }

    fn wants_entity(&self) -> bool {
        self.entry.is_none()
    }

    fn wants_raw_text(&self) -> bool {
        self.entry.is_some()
    }

    fn step_from_selection(&self, ctx: &ToolCtx<'_>) -> Option<StepInput> {
        let mut selected = ctx.selection.iter();
        let (id, None) = (selected.next()?, selected.next()) else {
            return None;
        };
        match &ctx.doc.entities().get(id)?.geom {
            Geometry::Text(text) => Some(StepInput::Entity {
                id,
                at: text.position,
            }),
            _ => None,
        }
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        match (&mut self.entry, input) {
            (None, StepInput::Entity { id, .. }) => {
                match ctx.doc.entities().get(id).map(|e| &e.geom) {
                    Some(Geometry::Text(text)) => {
                        self.entry = Some(TextEntry::editing(id, text, ctx));
                        StepOutcome::Continue
                    }
                    _ => StepOutcome::Reject("文字をクリックしてください".to_owned()),
                }
            }
            (None, StepInput::Enter | StepInput::SelectionReady) => StepOutcome::Finish,
            (None, _) => StepOutcome::Reject("直す文字をクリックしてください".to_owned()),

            (Some(entry), StepInput::Word(text)) => {
                entry.text.content = text;
                entry.settle();
                StepOutcome::Continue
            }
            (Some(entry), StepInput::Enter | StepInput::SelectionReady) => {
                match (entry.outcome(), entry.target()) {
                    (Outcome::Ready(text), Some(id)) => StepOutcome::Apply(replacing(id, text)),
                    (Outcome::Invalid(why), _) => StepOutcome::Reject(why),
                    (Outcome::Blank, _) => StepOutcome::Done(Self::KEPT_AS_IS.to_owned()),
                    _ => StepOutcome::Done("文字は変わっていません".to_owned()),
                }
            }
            (Some(_), _) => {
                StepOutcome::Reject("先に、打っている文字を確定してください".to_owned())
            }
        }
    }

    fn keep_on_cancel(&self, ctx: &ToolCtx<'_>) -> Option<(Box<dyn Command>, String)> {
        self.entry.as_ref()?.kept(ctx)
    }

    fn text_entry(&self) -> Option<&TextEntry> {
        self.entry.as_ref()
    }

    fn text_entry_mut(&mut self) -> Option<&mut TextEntry> {
        self.entry.as_mut()
    }

    fn close_entry(&mut self) -> bool {
        self.entry = None;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::average_time;
    use cad_core::geom::tolerance::eq_len;

    #[test]
    fn the_first_height_looks_the_same_at_any_scale() {
        for (px_len, want) in [
            (1.0, 15.0),
            (0.1, 1.5),
            (0.01, 0.15),
            (0.156, 2.5),
            (10.0, 150.0),
            (62.0, 1000.0),
        ] {
            let got = first_height(px_len);
            assert_eq!(fmt_short(got), fmt_short(want), "1px = {px_len}");
            let px = got / px_len;
            assert!((12.0..=20.0).contains(&px), "{px}px");
        }
        for odd in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert!(first_height(odd) > 0.0, "{odd}");
        }
    }

    #[test]
    fn a_wrap_box_gives_the_same_place_from_any_corner() {
        let (a, b) = (Point2::new(10.0, 20.0), Point2::new(110.0, 50.0));
        let (c, d) = (Point2::new(10.0, 50.0), Point2::new(110.0, 20.0));
        for (from, to) in [(a, b), (b, a), (c, d), (d, c)] {
            let frame = WrapBox::new(from, to, 0.0);
            assert!(eq_len(frame.width(), 100.0));
            for (h, x) in [
                (HAlign::Left, 10.0),
                (HAlign::Center, 60.0),
                (HAlign::Right, 110.0),
            ] {
                let p = frame.anchor(h);
                assert!(eq_len(p.x, x) && eq_len(p.y, 50.0), "{p:?}");
            }
        }
    }

    /// 長い文字でも、変わっていない間は毎フレーム求め直さない。
    #[test]
    fn an_unchanged_entry_is_not_measured_again() {
        for count in [10_000, 100_000] {
            let mut entry = TextEntry::new(Text::new(Point2::ORIGIN, 2.5, "あ".repeat(count)));
            let changed = average_time(3, || {
                entry.measured = None;
                entry.settle();
            });
            let unchanged = average_time(20, || {
                entry.settle();
                std::hint::black_box((entry.frame(), entry.problem()));
            });
            println!("{count} 字: 変わったとき {changed:?}、変わらないとき {unchanged:?}");
            assert!(unchanged * 5 < changed, "{unchanged:?} / {changed:?}");
        }
    }
}
