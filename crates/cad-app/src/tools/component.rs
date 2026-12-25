//! コンポーネントの定義と配置のツール。
//!
//! # `COMPONENT` は選択をその場でインスタンスに置き換える
//!
//! AutoCAD の `BLOCK` は選択した要素を**消す**。定義はできているが画面から
//! 図形が消えるので、続けて `INSERT` するまで何も無い状態になる。
//!
//! ここでは Figma の「コンポーネント化」と同じく、
//! **選択をその場で 1 つのインスタンスに置き換える**。
//! 見た目は変わらないまま、以後は定義を編集すれば全体に反映される。
//! 「作ったのに消えた」という驚きが無く、モーダルな往復も要らない。
//!
//! # 対話
//!
//! ```text
//! COMPONENT → 選択 → Enter → 基点 → 名前（Enter で既定名）
//! INSERT    → 名前 → 位置 → 回転角（Enter で 0）→ 倍率（Enter で 1）
//! ```

use cad_core::command::{
    DefineComponent, DeleteEntities, InsertInstance, MacroCommand, SetDefinitionContents,
};
use cad_core::component::{
    layer_to_replace, would_create_cycle, DefinitionTable, Instance, Placement,
};
use cad_core::geom::Point2;
use cad_core::{DefinitionId, Entity, Geometry};

use crate::cmdline::{coord, prompt};
use crate::drafting::normalize_deg;
use crate::editing::{EditSession, ENTER_COMMAND, EXIT_COMMAND};
use crate::properties::fmt_short;

use super::{StepInput, StepOutcome, Tool, ToolCtx};

/// 打たれた名前と定義名の照合の結果。
#[derive(Debug, PartialEq, Eq)]
enum NameMatch<'a, T> {
    Found(T),
    /// 表記の違いを無視すると 2 つ以上に当たる。当たった名前（定義表の順）。
    Ambiguous(Vec<&'a str>),
    NotFound,
}

/// 大文字小文字・全角半角・長音とハイフンの違いを落とした形。
fn fold_name(name: &str) -> String {
    coord::normalize_ascii(name).trim().to_uppercase()
}

/// `typed` に当たる名前を `names` から選ぶ。先に当たった段で決める。
///
/// 1. 打ったままの完全一致
/// 2. 大文字小文字・全角半角・長音とハイフンの違いを落として（[`fold_name`]）比べる。
///    1 つならそれ、**2 つ以上なら選ばない**（どれかを黙って書き換えないように）。
///    長音が `-` に変わって作られた定義（`コンポ-ネント2`）もここで引ける（Issue #105）
/// 3. 近い名前が 1 つも無いときだけ、数の書き方を読み替える（`1.50` → `1.5`）
fn match_name<'a, T: Copy>(names: &[(T, &'a str)], typed: &str) -> NameMatch<'a, T> {
    let exact = |wanted: &str| names.iter().find(|(_, n)| *n == wanted).map(|(id, _)| *id);
    if let Some(id) = exact(typed) {
        return NameMatch::Found(id);
    }

    let folded = fold_name(typed);
    let near: Vec<(T, &str)> = names
        .iter()
        .copied()
        .filter(|(_, n)| fold_name(n) == folded)
        .collect();
    match near.as_slice() {
        [] => coord::parse_number(typed)
            .and_then(|n| exact(&super::edit::format_number_name(n)))
            .map_or(NameMatch::NotFound, NameMatch::Found),
        [(id, _)] => NameMatch::Found(*id),
        _ => NameMatch::Ambiguous(near.iter().map(|(_, n)| *n).collect()),
    }
}

/// 打たれた名前で定義を引く。INSERT / BIND / PARAM / REDEFINE で同じ読み方・同じ断り方をする。
///
/// 読み方は [`match_name`]。引けなければ、次に何を打てばよいかの案内を返す。
pub(super) fn resolve_definition(
    table: &DefinitionTable,
    name: &str,
) -> Result<DefinitionId, String> {
    let names: Vec<(DefinitionId, &str)> =
        table.iter().map(|(id, d)| (id, d.name.as_str())).collect();
    match match_name(&names, name) {
        NameMatch::Found(id) => Ok(id),
        NameMatch::Ambiguous(near) => Err(format!(
            "「{name}」に近い名前が複数あります: {}。一覧の綴りのとおりに打ってください",
            near.join("、")
        )),
        NameMatch::NotFound if names.is_empty() => {
            Err("コンポーネントがまだありません（COMPONENT で作成してください）".to_owned())
        }
        NameMatch::NotFound => {
            let known: Vec<&str> = names.iter().map(|(_, n)| *n).collect();
            Err(format!(
                "「{name}」がありません。あるのは: {}",
                known.join(" / ")
            ))
        }
    }
}

/// 名前を打つ段階で座標の書式が打たれたときの断り。COMPONENT と GROUP で使う。
pub(super) fn coordinate_is_not_a_name(text: &str) -> String {
    format!(
        "「{}」は座標の書式なので名前にできません。別の名前を入力してください",
        text.trim()
    )
}

/// 選択からコンポーネント定義を作り、その場でインスタンスに置き換える。
#[derive(Debug, Default, Clone)]
pub struct ComponentTool {
    state: State,
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
enum State {
    /// 選択待ち。
    #[default]
    Selecting,
    /// 基点の指定待ち。
    Origin,
    /// 名前の入力待ち。
    Naming { origin: Point2 },
}

impl Tool for ComponentTool {
    fn name(&self) -> &'static str {
        "COMPONENT"
    }

    fn prompt(&self) -> String {
        match self.state {
            State::Selecting => "オブジェクトを選択 (Enter で確定):".to_owned(),
            State::Origin => "基点を指定:".to_owned(),
            State::Naming { .. } => "コンポーネント名を入力 <Enter で既定名>:".to_owned(),
        }
    }

    fn wants_selection(&self) -> bool {
        true
    }

    /// 名前は打ったまま受ける（長音を `-` に直さない。大文字にもしない）。
    fn wants_raw_text(&self) -> bool {
        matches!(self.state, State::Naming { .. })
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        match (self.state, input) {
            (State::Selecting, StepInput::SelectionReady) => {
                if ctx.selection.is_empty() {
                    return StepOutcome::Finish;
                }
                self.state = State::Origin;
                StepOutcome::Continue
            }
            (State::Origin, StepInput::Point(p)) => {
                self.state = State::Naming { origin: p };
                StepOutcome::Continue
            }
            (State::Naming { origin }, StepInput::Enter) => {
                self.commit(ctx, origin, ctx.doc.definitions().next_default_name())
            }
            // 生の文字列で届くので、座標を打ったぶんはここで断る。
            (State::Naming { origin }, StepInput::Word(w)) => match coord::parse(&w) {
                Some(_) => StepOutcome::Reject(coordinate_is_not_a_name(&w)),
                None => self.commit(ctx, origin, w.trim().to_owned()),
            },
            (State::Naming { .. }, StepInput::Point(_)) => {
                StepOutcome::Reject("コンポーネント名を入力してください".to_owned())
            }

            (_, StepInput::Enter | StepInput::SelectionReady) => StepOutcome::Finish,
            (State::Origin, _) => StepOutcome::Reject("基点を指定してください".to_owned()),
            (_, _) => StepOutcome::Reject("入力を解釈できません".to_owned()),
        }
    }
}

impl ComponentTool {
    /// 定義を作り、選択を 1 つのインスタンスへ置き換える。
    ///
    /// 3 つのコマンドを [`MacroCommand`] で 1 手にまとめる。
    /// 別々に積むと Undo が 3 回必要になり、「1 操作 = 1 Undo」が崩れる。
    fn commit(&self, ctx: &ToolCtx<'_>, origin: Point2, def_name: String) -> StepOutcome {
        let targets = ctx.selection.to_vec();
        if targets.is_empty() {
            return StepOutcome::Finish;
        }
        if ctx.doc.definitions().by_name(&def_name).is_some() {
            return StepOutcome::Reject(format!("コンポーネント「{def_name}」は既にあります"));
        }

        // 定義の中身は選択の複製。**インスタンスは中身に含めない**
        // （自分を含む定義になり、循環する）。
        let mut contents: Vec<Entity> = Vec::with_capacity(targets.len());
        for id in &targets {
            let Some(entity) = ctx.doc.entities().get(*id) else {
                return StepOutcome::Reject("選択が古くなっています".to_owned());
            };
            contents.push(entity.clone());
        }

        let layer = layer_to_replace(&contents, ctx.layer, ctx.doc.layers());
        let layer = layer.unwrap_or(ctx.layer);

        // 見た目は変わらないので、できたことを言葉で伝える。
        let done = format!("「{def_name}」を作りました（図形 {} 個）", targets.len());
        let command = MacroCommand::new(
            "COMPONENT",
            vec![
                Box::new(DefineComponent::new(
                    "COMPONENT",
                    def_name.clone(),
                    origin,
                    contents,
                )),
                Box::new(DeleteEntities::new("COMPONENT", targets)),
                // 定義の ID は前のコマンドから受け取れないので、名前で引き直す。
                Box::new(InsertNewlyDefined::new(def_name, origin, layer)),
            ],
        );
        StepOutcome::ApplyAndTell(Box::new(command), done)
    }
}

/// 名前で定義を引いてから配置するコマンド。
///
/// [`MacroCommand`] の中では前のコマンドの結果（`DefinitionId`）を受け取れない。
/// **`DefinitionId` を作る側と使う側が同じ手に入っているので、名前で橋渡しする。**
///
/// 「定義表の最後の 1 件」を使う手もあるが、Redo では `DefineComponent` が
/// 定義を元の ID に戻すため「最後」であることが自明でなくなる。
/// 名前は一意で安定なので、そちらで引く。
///
/// 引くのは初回だけ。以後は同じ [`InsertInstance`] を使い回す（作り直すとインスタンスの ID が
/// 変わり、それを指す後のコマンドがやり直せなくなる。ADR-0051）。
#[derive(Debug)]
struct InsertNewlyDefined {
    def_name: String,
    origin: Point2,
    layer: cad_core::LayerId,
    /// 初回に作る。取り消しても捨てない。
    inner: Option<InsertInstance>,
}

impl InsertNewlyDefined {
    fn new(def_name: String, origin: Point2, layer: cad_core::LayerId) -> Self {
        Self {
            def_name,
            origin,
            layer,
            inner: None,
        }
    }
}

impl cad_core::Command for InsertNewlyDefined {
    fn execute(&mut self, ctx: &mut cad_core::EditCtx<'_>) -> cad_core::Result<()> {
        let inner = match &mut self.inner {
            Some(inner) => inner,
            None => {
                let def = ctx
                    .definitions()
                    .by_name(&self.def_name)
                    .ok_or(cad_core::CadError::DefinitionNotFound)?;
                let at = Placement::at(self.origin);
                self.inner
                    .insert(InsertInstance::new("COMPONENT", def, at, self.layer))
            }
        };
        inner.execute(ctx)
    }

    fn undo(&mut self, ctx: &mut cad_core::EditCtx<'_>) -> cad_core::Result<()> {
        match &mut self.inner {
            Some(inner) => inner.undo(ctx),
            None => Ok(()),
        }
    }

    fn name(&self) -> &'static str {
        "COMPONENT"
    }
}

// ---------------------------------------------------------------------------
// INSERT
// ---------------------------------------------------------------------------

/// いまの編集の中に `def` を置けない理由。置けるなら `None`。
///
/// 編集中のコンポーネント自身や、それを含むものを置くと、`ENDCOMP` が書き戻せない
/// （自分を含む定義になる。ADR-0067）。描き終えてから断られないよう、選ぶ時点で断る。
/// 編集していなければ、何を置いても循環しない。
#[must_use]
pub fn insert_refusal(
    defs: &DefinitionTable,
    editing: Option<&EditSession>,
    def: DefinitionId,
) -> Option<String> {
    let edited = editing?.definition();
    if !would_create_cycle(edited, def, defs) {
        return None;
    }
    let name = |id| defs.get(id).map_or("", |d| d.name.as_str());
    Some(if def == edited {
        format!(
            "「{}」は編集中のコンポーネントなので、この中には置けません",
            name(def)
        )
    } else {
        format!(
            "「{}」は編集中の「{}」を含んでいるので、この中には置けません",
            name(def),
            name(edited)
        )
    })
}

/// `origin` から `to` への向きを回転角にする。同じ点なら 0。
fn rotation_toward(origin: Point2, to: Point2) -> f64 {
    let dir = to - origin;
    if dir.is_zero() {
        0.0
    } else {
        dir.angle()
    }
}

/// カーソルのそばに出す数値。桁が多ければ `1.500e300` の形にする（打ちかけの `1e300` を、数百桁の
/// 文字にしない）。
fn fmt_readout(v: f64) -> String {
    let short = fmt_short(v);
    if short.len() > 12 {
        format!("{v:.3e}")
    } else {
        short
    }
}

/// コンポーネントを配置する。
///
/// 位置・回転角・倍率のどの段階でも、いま確定したら置かれる形を、仮の形で見せる（Issue #142）。
#[derive(Debug, Default, Clone)]
pub struct InsertTool {
    state: InsertState,
}

impl InsertTool {
    /// **定義を決めた状態で始める。**
    ///
    /// パネルの「配置」ボタンから呼ぶ。名前を打つ段階を飛ばせるので、
    /// 日本語入力を通さずに配置できる。
    #[must_use]
    pub fn for_definition(def: cad_core::DefinitionId) -> Self {
        Self {
            state: InsertState::Position { def },
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
enum InsertState {
    /// 定義名の入力待ち。
    #[default]
    Naming,
    /// 位置の指定待ち。
    Position { def: cad_core::DefinitionId },
    /// 回転角の入力待ち。
    Rotation {
        def: cad_core::DefinitionId,
        origin: Point2,
    },
    /// 倍率の入力待ち。
    Scale {
        def: cad_core::DefinitionId,
        origin: Point2,
        rotation: f64,
    },
}

impl Tool for InsertTool {
    fn name(&self) -> &'static str {
        "INSERT"
    }

    fn prompt(&self) -> String {
        match self.state {
            InsertState::Naming => "コンポーネント名を入力:".to_owned(),
            InsertState::Position { .. } => "挿入位置を指定:".to_owned(),
            InsertState::Rotation { .. } => "回転角を指定 <Enter で 0>:".to_owned(),
            InsertState::Scale { .. } => "倍率を指定 <Enter で 1>:".to_owned(),
        }
    }

    /// 回転角は、挿入位置からの向きをクリックしても決められる。その基準点（ROTATE の基点と同じ）。
    fn last_point(&self) -> Option<Point2> {
        match self.state {
            InsertState::Rotation { origin, .. } => Some(origin),
            _ => None,
        }
    }

    /// 定義名の段階だけ打ったまま受ける。回転角・倍率は数値として読ませる。
    fn wants_raw_text(&self) -> bool {
        matches!(self.state, InsertState::Naming)
    }

    fn takes_point(&self) -> bool {
        matches!(
            self.state,
            InsertState::Position { .. } | InsertState::Rotation { .. }
        )
    }

    fn click_confirms_typed(&self) -> bool {
        matches!(
            self.state,
            InsertState::Rotation { .. } | InsertState::Scale { .. }
        )
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        match (self.state, input) {
            // ---- 定義名 ----
            (InsertState::Naming, StepInput::Word(w)) => self.pick_definition(ctx, w.trim()),
            (InsertState::Naming, StepInput::Enter) => {
                if ctx.doc.definitions().is_empty() {
                    return StepOutcome::Reject(
                        "コンポーネントがまだありません（COMPONENT で作成してください）".to_owned(),
                    );
                }
                StepOutcome::Reject("コンポーネント名を入力してください".to_owned())
            }

            // ---- 位置 ----
            (InsertState::Position { def }, StepInput::Point(p)) => {
                self.state = InsertState::Rotation { def, origin: p };
                StepOutcome::Continue
            }
            // パネルの「配置」からは 1 手目がここで、仮の形はもう出ている。`Finish` だと黙って消える。
            (InsertState::Position { .. }, StepInput::Enter) => {
                StepOutcome::Reject(prompt::parse(&self.prompt()).request())
            }

            // ---- 回転角（度で入力する。座標入力の `@100<45` と同じ約束）----
            (InsertState::Rotation { def, origin }, StepInput::Enter) => {
                self.state = InsertState::Scale {
                    def,
                    origin,
                    rotation: 0.0,
                };
                StepOutcome::Continue
            }
            (InsertState::Rotation { def, origin }, StepInput::Number(deg)) => {
                if !deg.is_finite() {
                    return StepOutcome::Reject("回転角が数値として不正です".to_owned());
                }
                self.state = InsertState::Scale {
                    def,
                    origin,
                    rotation: deg.to_radians(),
                };
                StepOutcome::Continue
            }
            // 点で回転を示す。基点からの方向を角度にする。
            (InsertState::Rotation { def, origin }, StepInput::Point(p)) => {
                self.state = InsertState::Scale {
                    def,
                    origin,
                    rotation: rotation_toward(origin, p),
                };
                StepOutcome::Continue
            }

            // ---- 倍率 ----
            (
                InsertState::Scale {
                    def,
                    origin,
                    rotation,
                },
                StepInput::Enter,
            ) => Self::commit(ctx, def, origin, rotation, 1.0),
            (
                InsertState::Scale {
                    def,
                    origin,
                    rotation,
                },
                StepInput::Number(s),
            ) => Self::commit(ctx, def, origin, rotation, s),

            (_, StepInput::SelectionReady) => StepOutcome::Finish,
            (InsertState::Naming, _) => {
                StepOutcome::Reject("コンポーネント名を入力してください".to_owned())
            }
            (InsertState::Position { .. }, _) => {
                StepOutcome::Reject("挿入位置を指定してください".to_owned())
            }
            (InsertState::Scale { .. }, StepInput::Point(_)) => StepOutcome::Reject(
                "倍率は数字で打ってください。1 倍のままなら Enter か右クリック".to_owned(),
            ),
            (_, _) => StepOutcome::Reject("数値を指定してください".to_owned()),
        }
    }

    /// 倍率は点で決められないので、カーソルでは変わらない。打ちかけの数値を、確定する前に映す。
    fn preview(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Vec<Geometry> {
        let (def, placement) = match self.state {
            InsertState::Naming => return Vec::new(),
            InsertState::Position { def } => (def, Placement::new(cursor, 0.0, 1.0, false)),
            InsertState::Rotation { def, origin } => {
                let typed = ctx.typed.map(f64::to_radians);
                let rotation = typed.unwrap_or_else(|| rotation_toward(origin, cursor));
                (def, Placement::new(origin, rotation, 1.0, false))
            }
            InsertState::Scale {
                def,
                origin,
                rotation,
            } => {
                let scale = ctx.typed.unwrap_or(1.0);
                (def, Placement::new(origin, rotation, scale, false))
            }
        };
        // 置くレイヤが非表示なら、置いても見えない。
        let shows = ctx.doc.layers().get(ctx.layer).is_some_and(|l| l.visible);
        match placement {
            Ok(placement) if shows => vec![Geometry::Instance(Instance::new(def, placement))],
            _ => Vec::new(),
        }
    }

    fn readout(&self, cursor: Point2, ctx: &ToolCtx<'_>) -> Option<String> {
        match self.state {
            InsertState::Naming | InsertState::Position { .. } => None,
            InsertState::Rotation { origin, .. } => {
                let degrees = ctx.typed.unwrap_or_else(|| {
                    let pointed = rotation_toward(origin, cursor).to_degrees();
                    // カーソルの向きは端数だらけなので、読める桁までにする。
                    normalize_deg((pointed * 10.0).round() / 10.0)
                });
                Some(format!("回転角 {}°", fmt_readout(degrees)))
            }
            InsertState::Scale { .. } => {
                Some(format!("倍率 {}", fmt_readout(ctx.typed.unwrap_or(1.0))))
            }
        }
    }

    fn about_to_place(&self) -> Option<DefinitionId> {
        match self.state {
            InsertState::Position { def } => Some(def),
            _ => None,
        }
    }
}

impl InsertTool {
    fn pick_definition(&mut self, ctx: &ToolCtx<'_>, name: &str) -> StepOutcome {
        let defs = ctx.doc.definitions();
        let picked = resolve_definition(defs, name).and_then(|def| {
            match insert_refusal(defs, ctx.editing, def) {
                Some(reason) => Err(reason),
                None => Ok(def),
            }
        });
        match picked {
            Ok(def) => {
                self.state = InsertState::Position { def };
                StepOutcome::Continue
            }
            Err(message) => StepOutcome::Reject(message),
        }
    }

    fn commit(
        ctx: &ToolCtx<'_>,
        def: cad_core::DefinitionId,
        origin: Point2,
        rotation: f64,
        scale: f64,
    ) -> StepOutcome {
        // 倍率 0 は図形を点に潰し、負値は鏡像になる（反転は MIRROR を使う）。
        // `SCALE` コマンドと同じ約束。
        match Placement::new(origin, rotation, scale, false) {
            Ok(placement) => StepOutcome::Apply(Box::new(InsertInstance::new(
                "INSERT", def, placement, ctx.layer,
            ))),
            Err(_) => StepOutcome::Reject(
                "倍率は 0 より大きい値を指定してください（反転は MIRROR）".to_owned(),
            ),
        }
    }
}

// ---------------------------------------------------------------------------
// EDITCOMP — 定義の中身を選択で差し替える
// ---------------------------------------------------------------------------

/// 選択した要素で、既存のコンポーネント定義の中身を差し替える。
///
/// インプレース編集（定義に入って編集する）は段階 3。ここでは
/// **「新しい中身を選んで差し替える」**という最小の形を先に用意する。
/// これだけで「定義を編集すると全インスタンスが追従する」を UI から試せる。
#[derive(Debug, Default, Clone)]
pub struct RedefineTool {
    state: RedefineState,
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
enum RedefineState {
    #[default]
    Selecting,
    Origin,
    Naming {
        origin: Point2,
    },
}

impl Tool for RedefineTool {
    fn name(&self) -> &'static str {
        "REDEFINE"
    }

    fn prompt(&self) -> String {
        match self.state {
            RedefineState::Selecting => "新しい中身を選択 (Enter で確定):".to_owned(),
            RedefineState::Origin => "基点を指定:".to_owned(),
            RedefineState::Naming { .. } => "差し替えるコンポーネント名:".to_owned(),
        }
    }

    fn wants_selection(&self) -> bool {
        true
    }

    fn wants_raw_text(&self) -> bool {
        matches!(self.state, RedefineState::Naming { .. })
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        match (self.state, input) {
            (RedefineState::Selecting, StepInput::SelectionReady) => {
                if ctx.selection.is_empty() {
                    return StepOutcome::Finish;
                }
                self.state = RedefineState::Origin;
                StepOutcome::Continue
            }
            (RedefineState::Origin, StepInput::Point(p)) => {
                self.state = RedefineState::Naming { origin: p };
                StepOutcome::Continue
            }
            (RedefineState::Naming { origin }, StepInput::Word(w)) => {
                Self::commit(ctx, origin, w.trim())
            }
            (_, StepInput::Enter | StepInput::SelectionReady) => StepOutcome::Finish,
            (RedefineState::Origin, _) => StepOutcome::Reject("基点を指定してください".to_owned()),
            (_, _) => StepOutcome::Reject("コンポーネント名を入力してください".to_owned()),
        }
    }
}

impl RedefineTool {
    fn commit(ctx: &ToolCtx<'_>, origin: Point2, name: &str) -> StepOutcome {
        let def = match resolve_definition(ctx.doc.definitions(), name) {
            Ok(def) => def,
            Err(message) => return StepOutcome::Reject(message),
        };
        // 差し替えても、いまの編集を終えたときに、図面に出ている中身で上書きされて消える。
        if let Some(editing) = ctx.editing.filter(|e| e.definition() == def) {
            let name = editing.component(ctx.doc);
            return StepOutcome::Reject(format!(
                "「{name}」は編集中なので差し替えられません。先に {EXIT_COMMAND} で終えてください"
            ));
        }

        let targets = ctx.selection.to_vec();
        let mut contents: Vec<Entity> = Vec::with_capacity(targets.len());
        for id in &targets {
            let Some(entity) = ctx.doc.entities().get(*id) else {
                return StepOutcome::Reject("選択が古くなっています".to_owned());
            };
            // 差し替える定義自身のインスタンスを中身にすると循環する。
            // コマンド側でも弾かれるが、先に分かる案内を出す。
            if let Geometry::Instance(i) = &entity.geom {
                if i.definition == def {
                    return StepOutcome::Reject(
                        "差し替え先のコンポーネント自身は中身にできません".to_owned(),
                    );
                }
            }
            contents.push(entity.clone());
        }

        // 選んだ要素は定義へ移すので図面からは消す。
        StepOutcome::Apply(Box::new(MacroCommand::new(
            "REDEFINE",
            vec![
                Box::new(SetDefinitionContents::new(
                    "REDEFINE", def, origin, contents,
                )),
                Box::new(DeleteEntities::new("REDEFINE", targets)),
            ],
        )))
    }
}

// ---------------------------------------------------------------------------
// EDITCOMP — 定義をその場で編集する
// ---------------------------------------------------------------------------

/// インスタンスをクリックして、その定義の編集に入る。
///
/// 編集そのものは既存のツールで行い、終わったら `ENDCOMP` で書き戻す。
/// **モーダルにしない**（周りの図形が見えたまま、いつものコマンドが使える）。
#[derive(Debug, Default, Clone)]
pub struct EditComponentTool;

impl Tool for EditComponentTool {
    fn name(&self) -> &'static str {
        ENTER_COMMAND
    }

    fn prompt(&self) -> String {
        "編集するコンポーネントの配置をクリック:".to_owned()
    }

    fn wants_entity(&self) -> bool {
        true
    }

    /// 編集の中で別の編集には入れない。覚えている編集は 1 つだけなので、入ると、いまの編集の
    /// 中身がばらの図形のまま図面に残る。
    fn refusal(&self, ctx: &ToolCtx<'_>) -> Option<String> {
        let editing = ctx.editing?;
        let name = editing.component(ctx.doc);
        let mut reason = format!("「{name}」を編集中です。先に {EXIT_COMMAND} で終えてください");
        // 中のコンポーネントを直したくて始めたのかもしれない。終えてから同じ所をクリックしても、
        // 外側（いま編集しているもの）の編集にまた入るので、どこから入るかまで書く。
        let (members, _) = editing.members(ctx.doc);
        let mut contents = members.iter().filter_map(|id| ctx.doc.entities().get(*id));
        if contents.any(|e| matches!(e.geom, Geometry::Instance(_))) {
            reason += &format!(
                "\n  中のコンポーネントを直すなら、終えてから図面に別に配置して、\
                 そちらを {ENTER_COMMAND} してください"
            );
        }
        Some(reason)
    }

    /// 配置を 1 つだけ選んであれば、クリックせずにその中へ入る。ほかの図形も選んであるときは、どれを
    /// 編集したいのか分からないので、クリックを待つ。
    fn step_from_selection(&self, ctx: &ToolCtx<'_>) -> Option<StepInput> {
        let mut selected = ctx.selection.iter();
        let (id, None) = (selected.next()?, selected.next()) else {
            return None;
        };
        match &ctx.doc.entities().get(id)?.geom {
            Geometry::Instance(inst) => {
                let at = inst.placement.origin;
                Some(StepInput::Entity { id, at })
            }
            _ => None,
        }
    }

    fn step(&mut self, input: StepInput, ctx: &ToolCtx<'_>) -> StepOutcome {
        match input {
            StepInput::Entity { id, .. } => {
                let Some(entity) = ctx.doc.entities().get(id) else {
                    return StepOutcome::Reject("選択が古くなっています".to_owned());
                };
                let Geometry::Instance(inst) = &entity.geom else {
                    return StepOutcome::Reject(
                        "コンポーネントの配置をクリックしてください".to_owned(),
                    );
                };
                if ctx.doc.definitions().get(inst.definition).is_none() {
                    return StepOutcome::Reject("コンポーネントが見つかりません".to_owned());
                }
                StepOutcome::EditComponent(id)
            }
            StepInput::Point(_) => StepOutcome::Reject("配置の上をクリックしてください".to_owned()),
            StepInput::Enter | StepInput::SelectionReady => StepOutcome::Finish,
            _ => StepOutcome::Reject("配置をクリックしてください".to_owned()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{match_name, NameMatch};

    fn find<'a>(names: &[&'a str], typed: &str) -> NameMatch<'a, usize> {
        let names: Vec<(usize, &str)> = names.iter().copied().enumerate().collect();
        match_name(&names, typed)
    }

    #[test]
    fn a_single_near_name_is_found() {
        for (name, typed) in [
            ("door", "DOOR"),
            ("door", "Door"),
            ("door", "ｄｏｏｒ"),
            ("ｄｏｏｒ", "door"),
            ("扉ー1", "扉-１"),
            ("コンポ-ネント2", "コンポーネント2"),
        ] {
            assert_eq!(
                find(&["枠", name], typed),
                NameMatch::Found(1),
                "{name} {typed}"
            );
        }
        assert_eq!(find(&["door"], "window"), NameMatch::NotFound);
        assert_eq!(find(&[], "door"), NameMatch::NotFound);
    }

    #[test]
    fn two_near_names_are_not_chosen() {
        assert_eq!(
            find(&["Door", "枠", "door"], "dOOr"),
            // 打ったままの名前は無く、表記の違いだけの名前が 2 つある。
            NameMatch::Ambiguous(vec!["Door", "door"])
        );
    }

    /// 近い名前が 2 つあるときは、読み替えた形がどちらかに一致しても聞く。
    #[test]
    fn a_former_reading_does_not_pick_among_near_names() {
        for (names, typed) in [
            (["コンポ-ネント1", "コンポーネント1"], "コンポーネント１"),
            (["DOOR", "door"], "Door"),
        ] {
            assert_eq!(
                find(&names, typed),
                NameMatch::Ambiguous(names.to_vec()),
                "{typed}"
            );
        }
        // 近い名前が 1 つなら、数として同じ別の名前より先。
        assert_eq!(find(&["007", "7"], "００７"), NameMatch::Found(0));
        assert_eq!(find(&["1E3", "1000"], "1e3"), NameMatch::Found(0));
        assert_eq!(find(&["7"], "００７"), NameMatch::Found(0));
        assert_eq!(find(&["1000"], "1e3"), NameMatch::Found(0));
    }

    #[test]
    fn exact_wins_over_near_names() {
        let names = ["DOOR", "door", "Door"];
        assert_eq!(find(&names, "door"), NameMatch::Found(1));
        assert_eq!(find(&names, "Door"), NameMatch::Found(2));
        assert_eq!(find(&names, "dOOr"), NameMatch::Ambiguous(names.to_vec()));
    }

    #[test]
    fn numeric_names_are_read_as_numbers() {
        assert_eq!(find(&["1.5", "1"], "1.50"), NameMatch::Found(0));
        assert_eq!(find(&["1.50", "1.5"], "1.50"), NameMatch::Found(0));
        assert_eq!(find(&["1.5", "1"], "１"), NameMatch::Found(1));
        assert_eq!(find(&["１"], "1"), NameMatch::Found(0));
    }
}
