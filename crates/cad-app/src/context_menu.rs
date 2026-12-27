//! 作図領域の右クリックと、そのメニュー（Issue #116、ADR-0052）。
//!
//! **右クリックは Enter。確定するものが何も無いときだけメニューを出す。** どちらにするかは
//! `app.rs` が決める。ここが持つのは、右クリックの判定・メニューの開閉・項目の並びまでで、
//! 選ばれた項目の実行も `app.rs`（キーやボタンと同じ経路を通す）。
//!
//! # egui の `Response::context_menu` を使わない理由
//!
//! 見た目は egui のメニュー（[`egui::Popup`]）だが、開閉は自分で決める。
//!
//! - 開くのは `secondary_clicked()` のときだけで、ゆっくり押した右クリックを黙って捨てる
//!   （左ボタンと同じ問題。ADR-0018）
//! - `Esc` はコマンドラインが先に奪うので、メニューが閉じずに選択が消える
//! - メニューの外のクリックは、閉じるのと同時に下の作図領域にも届き、選択や点の指定になる

use cad_core::snap::SnapKind;

use crate::cmdline::keys::DrawingKey;
use crate::cmdline::options::{Act, Choice};
use crate::render;
use crate::session::layers::LayerAct;
use crate::session::shape_menu::{PathMenu, ShapeAct};
use crate::session::AimChoice;
use crate::shortcuts;
use crate::snap::SnapOnce;

/// 押した位置からこれより大きく動いたら右クリックとして扱わない [px]。
///
/// 右ドラッグは今は何もしない操作なので、左ボタンの矩形選択（10px）と違って取り違える相手が無い。
/// 押しながら手が少し動いただけの右クリックを捨てないよう広めに取る。
const RIGHT_CLICK_SLOP_PX: f32 = 12.0;
/// 項目の最小の大きさ [px]。
const ITEM_MIN_SIZE: egui::Vec2 = egui::vec2(180.0, 24.0);
/// 項目の頭に印を描く場所の大きさ [px]。
const MARK_SPACE: egui::Vec2 = egui::vec2(16.0, 16.0);
/// メニューと、窓の上下の端とのあいだ [px]。メニューの枠も入る。
const EDGE_SPACE: f32 = 12.0;
/// 区切り線の高さ [px]（egui の既定）。
const SEPARATOR: f32 = 6.0;
/// 項目の左右の余白 [px]。
const ITEM_PAD: f32 = 6.0;

/// メニューの項目。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    /// 直前のコマンドを繰り返す。空の `Enter` と同じ。
    Repeat,
    /// キーと同じ操作（元に戻す・やり直す・消す・全選択）。
    Key(DrawingKey),
    /// コマンドを始める。リボンのボタンと同じ。
    Command(&'static str),
    /// 選択を解除する。`Esc` と同じ。
    Deselect,
    /// 図面の全体を表示する。
    ZoomAll,
    /// プロパティパネルを開閉する。`Ctrl+1` と同じ。
    Properties,
    /// 選んだ図形のレイヤを操作する。
    Layer(LayerAct),
    /// 次の 1 点の決め方を選ぶ。`END` などを打つのと同じ。
    Aim(AimChoice),
    /// 指したポリラインの頂点を増減する・開閉する。
    Shape(ShapeAct),
    /// プロンプトの選択肢を選ぶ（[`Situation::choices`] の番号）。その字を打つのと同じ。
    Choice(usize),
}

/// 項目の中身と有効・無効を決める、いまの状態。
#[derive(Clone, Copy, Debug)]
pub struct Situation<'a> {
    /// 空の `Enter` で繰り返すコマンド。
    pub last_command: Option<&'a str>,
    /// 取り消せる操作があるか。
    pub can_undo: bool,
    /// やり直せる操作があるか。
    pub can_redo: bool,
    /// 図形を選んでいるか。
    pub has_selection: bool,
    /// 直前に確定した点があるか。
    pub has_base: bool,
    /// 直前の点はあるのに、接点が決まらない段階か（円の直径など）。
    pub lacks_tangent: bool,
    /// レイヤの操作の対象の枚数。選んだ図形か、指したロック中の図形のレイヤ。
    pub layer_count: usize,
    /// 図形を選んだまま、その図形でない所で開いたか。指した所のレイヤに効くと思わせない。
    pub is_away: bool,
    /// ロックした図形の上で開いたか。
    pub on_locked: bool,
    /// そのレイヤを、現在レイヤにできるか（1 枚に決まり、まだ現在レイヤでない）。
    pub can_make_current: bool,
    /// レイヤの表示を戻せるか。
    pub layers: LayersShown,
    /// 指したポリラインの項目。ポリラインを指していなければ `None`。
    pub path: Option<PathMenu>,
    /// つなげる図形を 2 つ以上選んでいるか。
    pub can_join: bool,
    /// いまの段階の選択肢。
    pub choices: &'a [Choice],
}

/// 隠れているレイヤがあるか。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayersShown {
    /// 全部見えている。
    All,
    /// 隠れているものがある。
    SomeHidden,
    /// 絞っていて、その前の表示に戻せる。
    Isolated,
}

/// メニューの 1 行。
#[derive(Clone, Debug, PartialEq, Eq)]
struct Row {
    item: Item,
    label: String,
    /// 右に薄く出すキー。
    key: Option<String>,
    enabled: bool,
}

/// 選択に対して始めるコマンドと、項目の名前（コマンドの説明の書き出しと同じ言葉）。
const EDIT_COMMANDS: &[(&str, &str)] = &[
    ("MOVE", "移動"),
    ("COPY", "複写"),
    ("ROTATE", "回転"),
    ("SCALE", "拡大縮小"),
    ("MIRROR", "鏡像"),
];

/// 上から順の項目。区切り線でまとまりに分ける。
///
/// 使えない項目も消さずに薄く出す（状態で並びが変わると、押す場所を覚えられない）。ポリラインの項目だけは、
/// ポリラインを指したときに、「1 本につなぐ」は、つなげる図形を 2 つ以上選んだときに出す（両方は出さない）。
/// いちばん下に足すので、ほかの項目の場所は変わらない。
fn rows(now: &Situation<'_>) -> Vec<Vec<Row>> {
    let row = |item, label: &str, key: Option<String>, enabled| Row {
        item,
        label: label.to_owned(),
        key,
        enabled,
    };
    let by_key = |key: DrawingKey, label: &str, enabled| {
        row(
            Item::Key(key),
            label,
            shortcuts::main_label(key.command()),
            enabled,
        )
    };
    let repeat = now.last_command.map_or_else(
        || "直前のコマンドを繰り返す".to_owned(),
        |name| format!("{name} を繰り返す"),
    );
    let clipboard = vec![
        by_key(DrawingKey::Cut, "切り取り", now.has_selection),
        by_key(DrawingKey::Copy, "コピー", now.has_selection),
        by_key(DrawingKey::Paste, "貼り付け", true),
    ];
    let mut edit = vec![by_key(DrawingKey::Erase, "消す", now.has_selection)];
    edit.extend(EDIT_COMMANDS.iter().map(|(name, label)| {
        row(
            Item::Command(name),
            label,
            shortcuts::main_label(name),
            now.has_selection,
        )
    }));
    let mut groups = vec![
        vec![
            row(
                Item::Repeat,
                &repeat,
                Some("Enter".to_owned()),
                now.last_command.is_some(),
            ),
            by_key(DrawingKey::Undo, "元に戻す", now.can_undo),
            by_key(DrawingKey::Redo, "やり直す", now.can_redo),
        ],
        clipboard,
        edit,
        layer_rows(now),
        vec![
            row(
                Item::Command("SELECTSIMILAR"),
                "同じものを選ぶ",
                shortcuts::main_label("SELECTSIMILAR"),
                now.has_selection,
            ),
            by_key(DrawingKey::SelectAll, "全選択", true),
            row(
                Item::Deselect,
                "選択を解除",
                Some("Esc".to_owned()),
                now.has_selection,
            ),
        ],
        vec![
            row(Item::ZoomAll, "全体表示", None, true),
            row(
                Item::Properties,
                "プロパティ",
                shortcuts::main_label("PROPERTIES"),
                true,
            ),
        ],
    ];
    let join = || {
        let key = shortcuts::main_label("JOIN");
        vec![row(Item::Command("JOIN"), "1 本につなぐ", key, true)]
    };
    groups.extend(match now.path {
        Some(path) => Some(path_rows(path)),
        None => now.can_join.then(join),
    });
    groups
}

/// 指したポリラインの項目。
fn path_rows(path: PathMenu) -> Vec<Row> {
    let toggle = if path.is_closed {
        (ShapeAct::Open, "この辺を消して開く", path.can_toggle)
    } else {
        (ShapeAct::Close, "閉じる", path.can_toggle)
    };
    [
        (ShapeAct::AddVertex, "ここに頂点を足す", path.can_add),
        (ShapeAct::RemoveVertex, "この頂点を消す", path.can_remove),
        toggle,
    ]
    .map(|(act, label, enabled)| Row {
        item: Item::Shape(act),
        label: label.to_owned(),
        key: None,
        enabled,
    })
    .into()
}

/// 選んだ図形のレイヤの操作（ADR-0071）。最後の行は、絞っていれば元の表示へ、隠しただけなら全部を出す。
fn layer_rows(now: &Situation<'_>) -> Vec<Row> {
    let (back, label) = match now.layers {
        LayersShown::Isolated => (LayerAct::Restore, "レイヤの表示を戻す"),
        _ => (LayerAct::ShowAll, "レイヤをすべて表示"),
    };
    let chosen = now.layer_count > 0;
    // グループを選ぶと、何枚ものレイヤに一度に効くことがある。
    let of = match now.layer_count {
        1 if now.is_away => "選んだ図形のレイヤ".to_owned(),
        0 | 1 => "このレイヤ".to_owned(),
        n => format!("選んだ図形のレイヤ（{n} 枚）"),
    };
    let (lock, lock_label) = if now.on_locked {
        (LayerAct::Unlock, "のロックを外す")
    } else {
        (LayerAct::Lock, "をロック")
    };
    [
        (LayerAct::Isolate, format!("{of}だけ表示"), chosen),
        (LayerAct::Hide, format!("{of}を隠す"), chosen),
        (lock, format!("{of}{lock_label}"), chosen),
        (
            LayerAct::MakeCurrent,
            "現在レイヤにする".to_owned(),
            now.can_make_current,
        ),
        (back, label.to_owned(), now.layers != LayersShown::All),
    ]
    .map(|(act, label, enabled)| Row {
        item: Item::Layer(act),
        label,
        key: None,
        enabled,
    })
    .into()
}

/// 点を聞かれている間の `Shift`+右クリックで出す、いまの段階の選択肢と、次の 1 点の決め方。
fn aim_rows(now: &Situation<'_>) -> Vec<Vec<Row>> {
    let is_tangent = |choice| choice == AimChoice::Once(SnapOnce::Only(SnapKind::Tangent));
    let row = |choice: &AimChoice| Row {
        item: Item::Aim(*choice),
        label: choice.label().to_owned(),
        key: Some(choice.word().to_owned()),
        enabled: (now.has_base || !choice.needs_base())
            && !(now.lacks_tangent && is_tangent(*choice)),
    };
    let mut groups = vec![choice_rows(now.choices)];
    groups.retain(|group| !group.is_empty());
    groups.extend(AimChoice::GROUPS.map(|group| group.iter().map(row).collect()));
    groups
}

/// プロンプトの選択肢。`Enter` はただの右クリックなので、並べない。
fn choice_rows(choices: &[Choice]) -> Vec<Row> {
    let row = |(i, choice): (usize, &Choice)| match &choice.act {
        Act::Key(key) => Some(Row {
            item: Item::Choice(i),
            label: choice.name.clone(),
            key: Some(key.clone()),
            enabled: true,
        }),
        Act::Enter => None,
    };
    choices.iter().enumerate().filter_map(row).collect()
}

/// 開いているメニュー。
#[derive(Clone, Copy, Debug)]
struct Open {
    rows: fn(&Situation<'_>) -> Vec<Vec<Row>>,
    /// 右クリックした位置（画面座標）。
    at: egui::Pos2,
    /// 描いた範囲（前のフレーム）。外を押されたかの判定に使う。まだ描いていなければ `NOTHING`。
    rect: egui::Rect,
}

/// 作図領域の右ボタンとメニューの状態。
#[derive(Debug, Default)]
pub struct ContextMenu {
    /// 作図領域で右ボタンを押した位置。離すまでの間に大きく動いたら捨てる。
    press: Option<egui::Pos2>,
    open: Option<Open>,
    /// メニューの外を押して閉じ、そのボタンをまだ離していない。
    dismissing: bool,
    /// 乗せている、使える項目（前のフレーム）。
    hovered: Option<Item>,
}

impl ContextMenu {
    /// 開いているか。
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// 乗せている項目。押す前に、図面のどこに効くかを見せる。
    #[must_use]
    pub fn hovered(&self) -> Option<Item> {
        self.hovered.filter(|_| self.is_open())
    }

    /// `at` を左上にして開く。
    pub fn open(&mut self, at: egui::Pos2) {
        self.open_with(rows, at);
    }

    /// いまの段階の選択肢と、次の 1 点の決め方のメニューを開く。
    ///
    /// 選択肢の数は段階で変わるので、カーソルより上へ並べる。次の 1 点の決め方は、いつもカーソルの
    /// 右下の同じ所に出て、場所で覚えられる。
    pub fn open_aim(&mut self, at: egui::Pos2, choices: &[Choice]) {
        let rows = choice_rows(choices);
        let line = if rows.is_empty() { 0.0 } else { SEPARATOR };
        let above = line + rows.iter().map(|_| ITEM_MIN_SIZE.y).sum::<f32>();
        self.open_with(aim_rows, at - egui::vec2(0.0, above));
    }

    fn open_with(&mut self, rows: fn(&Situation<'_>) -> Vec<Vec<Row>>, at: egui::Pos2) {
        self.open = Some(Open {
            rows,
            at,
            rect: egui::Rect::NOTHING,
        });
        self.hovered = None;
    }

    /// 閉じて、右ボタンの状態も捨てる（図面を入れ替えたとき）。
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// フレームの頭で、メニューを閉じる操作があったかを見る。
    ///
    /// **コマンドラインの `begin_frame` より前に呼ぶ**（`Esc` を先に奪われないように）。
    ///
    /// - `Esc` … メニューだけを閉じる。選択は変えない
    /// - ほかのキー・文字・日本語の変換 … 閉じて、そのままコマンドラインへ流す。打ち始めた
    ///   コマンド名や `Ctrl+Z` が、メニューのせいで消えないように
    /// - メニューの外を押した … 閉じるだけ。離すまで作図領域は扱わない（[`Self::blocks_canvas`]）
    /// - 未保存の確認などのモーダルが開いた … 閉じる
    pub fn begin_frame(&mut self, ctx: &egui::Context, modal_open: bool) {
        let Some(open) = self.open else {
            return;
        };
        let escape = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        let (typed, pressed_outside) = ctx.input(|i| {
            (
                i.events.iter().any(is_typing),
                i.events.iter().any(|e| {
                    matches!(e, egui::Event::PointerButton { pos, pressed: true, .. }
                        if !open.rect.contains(*pos))
                }),
            )
        });
        if escape || typed || pressed_outside || modal_open {
            self.open = None;
        }
        self.dismissing = pressed_outside;
    }

    /// 作図領域がこのフレームのマウスのボタンを無視するか。メニューが開いている間と、外を押して
    /// 閉じたボタンを離すまで真。中ボタンのパンとホイールのズームは別（`input::collect_view_actions`）。
    pub fn blocks_canvas(&mut self, ui: &egui::Ui) -> bool {
        let blocks = self.is_open() || self.dismissing;
        if !ui.input(|i| i.pointer.any_down()) {
            self.dismissing = false;
        }
        blocks
    }

    /// 作図領域で右クリックされたら、その位置（離した所）を返す。毎フレーム呼ぶ。
    ///
    /// 左ボタンと同じ理由で `clicked_by()` だけに頼らない。ゆっくり押すと egui はドラッグとして
    /// 扱うので、離したことを合図にする（ADR-0018）。大きく動いたもの（右ドラッグ）と、ほかの
    /// ボタンを押しながらのもの（矩形選択・パンの途中）は数えない。
    pub fn right_click(&mut self, response: &egui::Response, ui: &egui::Ui) -> Option<egui::Pos2> {
        use egui::PointerButton::{Middle, Primary, Secondary};

        let (pressed, others_down, pos) = ui.input(|i| {
            (
                i.pointer.button_pressed(Secondary),
                i.pointer.button_down(Primary) || i.pointer.button_down(Middle),
                i.pointer.interact_pos(),
            )
        });
        if pressed {
            self.press = pos.filter(|_| response.contains_pointer());
        }
        let moved = self
            .press
            .zip(pos)
            .is_some_and(|(from, to)| from.distance(to) > RIGHT_CLICK_SLOP_PX);
        if moved || others_down {
            // 戻ってきても数えない。やめるつもりで動かしたのかもしれない。
            self.press = None;
        }
        let released = response.clicked_by(Secondary) || response.drag_stopped_by(Secondary);
        if !released {
            return None;
        }
        self.press.take().and(response.interact_pointer_pos())
    }

    /// 開いていれば描き、選ばれた項目を返す（選ばれたら閉じる）。
    pub fn show(&mut self, ctx: &egui::Context, now: &Situation<'_>) -> Option<Item> {
        let open = self.open.as_mut()?;
        let popup = egui::Popup::new(
            egui::Id::new("canvas_context_menu"),
            ctx.clone(),
            open.at,
            egui::LayerId::background(),
        )
        .kind(egui::PopupKind::Menu)
        .layout(egui::Layout::top_down_justified(egui::Align::Min))
        .style(egui::containers::menu::menu_style)
        // 閉じるのは `begin_frame` と、項目を選んだとき。
        .close_behavior(egui::PopupCloseBehavior::IgnoreClicks);

        let room = ctx.content_rect().height() - 2.0 * EDGE_SPACE;
        let shown = popup.show(|ui| {
            ui.spacing_mut().button_padding.x = ITEM_PAD;
            // 行のあいだに、押しても何も起きない隙間を作らない。
            ui.spacing_mut().item_spacing.y = 0.0;
            let (mut chosen, mut hovered) = (None, None);
            let mut list = |ui: &mut egui::Ui| {
                for (i, group) in (open.rows)(now).iter().enumerate() {
                    if i > 0 {
                        ui.separator();
                    }
                    for row in group {
                        let shown = show_row(ui, row);
                        if shown.clicked() {
                            chosen = Some(row.item);
                        }
                        if row.enabled && shown.hovered() {
                            hovered = Some(row.item);
                        }
                    }
                }
            };
            // 低い画面では、下の項目に届かなくなる。
            egui::ScrollArea::vertical()
                .max_height(room)
                // 指定しないと、下の端のそばで開いたときに、上へずれずに低くなる。
                .min_scrolled_height(room)
                .show(ui, |ui| list(ui));
            (chosen, hovered)
        })?;
        open.rect = shown.response.rect;
        // カーソル横の入力欄やヒントと重なっても、メニューを上に出す。
        ctx.move_to_top(shown.response.layer_id);
        let (chosen, hovered) = shown.inner;
        if hovered != self.hovered {
            // 図面はもう描き終えているので、印は次のフレームに出る。
            self.hovered = hovered;
            ctx.request_repaint();
        }
        if chosen.is_some() {
            self.open = None;
        }
        chosen
    }
}

/// 1 行を描く。
///
/// 次の 1 点の決め方には、作図領域と `OSNAP` の一覧に出るのと同じ印を付ける。
///
/// `Sense::click()` は `FOCUSABLE` を含むので、`Sense::CLICK` にする。キーボードのフォーカスは
/// いつもコマンドラインに置いておく（リボンのボタンと同じ。ADR-0037）。
fn show_row(ui: &mut egui::Ui, row: &Row) -> egui::Response {
    let label = egui::Atom::from(row.label.as_str());
    let mark_id = egui::Id::new("menu_mark");
    let atoms = match row.item {
        // 選択肢も、下に続く次の 1 点の決め方と、字の頭をそろえる。
        Item::Aim(_) | Item::Choice(_) => vec![egui::Atom::custom(mark_id, MARK_SPACE), label],
        _ => vec![label],
    };
    let mut button = egui::Button::new(egui::Atoms::from(atoms))
        .sense(egui::Sense::CLICK)
        .min_size(ITEM_MIN_SIZE);
    if let Some(key) = &row.key {
        button = button.shortcut_text(key);
    }
    ui.add_enabled_ui(row.enabled, |ui| {
        let shown = button.atom_ui(ui);
        let mark = match row.item {
            Item::Aim(choice) => choice.mark(),
            _ => None,
        };
        if let Some((rect, kind)) = shown.rect(mark_id).zip(mark) {
            let color = if row.enabled {
                render::ON_COLOR
            } else {
                ui.visuals().weak_text_color()
            };
            render::draw_snap_symbol(ui.painter(), rect.center(), kind, color);
        }
        shown.response
    })
    .inner
}

/// 文字やキーが打たれたか。`Shift` などの修飾キーだけなら打っていない（次のキーを待つ）。
fn is_typing(event: &egui::Event) -> bool {
    use egui::{Event, ImeEvent, Key};

    match event {
        Event::Key {
            key, pressed: true, ..
        } => !matches!(
            key,
            Key::ShiftLeft
                | Key::ShiftRight
                | Key::ControlLeft
                | Key::ControlRight
                | Key::AltLeft
                | Key::AltRight
                | Key::SuperLeft
                | Key::SuperRight
        ),
        Event::Text(text) | Event::Ime(ImeEvent::Preedit { text, .. } | ImeEvent::Commit(text)) => {
            !text.is_empty()
        }
        Event::Paste(_) => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools;

    const EVERYTHING: Situation<'_> = Situation {
        last_command: Some("LINE"),
        can_undo: true,
        can_redo: true,
        has_selection: true,
        has_base: true,
        lacks_tangent: false,
        layer_count: 1,
        is_away: false,
        on_locked: false,
        can_make_current: true,
        layers: LayersShown::Isolated,
        path: None,
        can_join: false,
        choices: &[],
    };

    /// 並びを「名前|キー」の行で書き出す。使えない項目は頭に `-`、区切りは空の行。
    fn listing(now: &Situation<'_>) -> Vec<String> {
        rows(now)
            .iter()
            .map(|group| {
                group
                    .iter()
                    .map(|r| {
                        format!(
                            "{}{}|{}",
                            if r.enabled { "" } else { "-" },
                            r.label,
                            r.key.as_deref().unwrap_or("")
                        )
                    })
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>()
            .join(&String::new())
    }

    #[test]
    fn rows_come_in_a_fixed_order_with_their_keys() {
        assert_eq!(
            listing(&EVERYTHING),
            vec![
                "LINE を繰り返す|Enter",
                "元に戻す|Ctrl+Z",
                "やり直す|Ctrl+Y",
                "",
                "切り取り|Ctrl+X",
                "コピー|Ctrl+C",
                "貼り付け|Ctrl+V",
                "",
                "消す|Delete",
                "移動|",
                "複写|",
                "回転|",
                "拡大縮小|",
                "鏡像|",
                "",
                "このレイヤだけ表示|",
                "このレイヤを隠す|",
                "このレイヤをロック|",
                "現在レイヤにする|",
                "レイヤの表示を戻す|",
                "",
                "同じものを選ぶ|",
                "全選択|Ctrl+A",
                "選択を解除|Esc",
                "",
                "全体表示|",
                "プロパティ|Ctrl+1",
            ]
        );
    }

    /// ポリラインの項目は、いちばん下に足す。ほかの項目の場所は変わらない。
    #[test]
    fn polyline_rows_are_added_at_the_bottom() {
        let path = PathMenu {
            is_closed: true,
            can_add: false,
            can_remove: true,
            can_toggle: false,
        };
        let on_path = listing(&Situation {
            path: Some(path),
            ..EVERYTHING
        });
        let usual = listing(&EVERYTHING);
        assert_eq!(on_path[..usual.len()], usual[..]);
        assert_eq!(
            on_path[usual.len()..],
            [
                "",
                "-ここに頂点を足す|",
                "この頂点を消す|",
                "-この辺を消して開く|"
            ]
        );
    }

    /// 「1 本につなぐ」もいちばん下。ポリラインの項目が出るときは、そちらだけ。
    #[test]
    fn joining_is_offered_below_everything_else() {
        let can_join = Situation {
            can_join: true,
            ..EVERYTHING
        };
        let mut wanted = listing(&EVERYTHING);
        wanted.extend([String::new(), "1 本につなぐ|".to_owned()]);
        assert_eq!(listing(&can_join), wanted);
        let path = Some(PathMenu {
            is_closed: false,
            can_add: true,
            can_remove: true,
            can_toggle: true,
        });
        let shown = listing(&Situation { path, ..can_join });
        assert!(!shown.iter().any(|r| r.contains("つなぐ")), "{shown:?}");
    }

    /// 使えない項目は、消さずに同じ場所で薄くする。
    #[test]
    fn unavailable_rows_stay_in_place() {
        let nothing = Situation {
            last_command: None,
            can_undo: false,
            can_redo: false,
            has_selection: false,
            has_base: false,
            lacks_tangent: false,
            layer_count: 0,
            is_away: false,
            on_locked: false,
            can_make_current: false,
            layers: LayersShown::All,
            path: None,
            can_join: false,
            choices: &[],
        };
        let off: Vec<String> = listing(&nothing)
            .into_iter()
            .filter(|r| r.starts_with('-'))
            .collect();
        assert_eq!(
            off,
            vec![
                "-直前のコマンドを繰り返す|Enter",
                "-元に戻す|Ctrl+Z",
                "-やり直す|Ctrl+Y",
                "-切り取り|Ctrl+X",
                "-コピー|Ctrl+C",
                "-消す|Delete",
                "-移動|",
                "-複写|",
                "-回転|",
                "-拡大縮小|",
                "-鏡像|",
                "-このレイヤだけ表示|",
                "-このレイヤを隠す|",
                "-このレイヤをロック|",
                "-現在レイヤにする|",
                "-レイヤをすべて表示|",
                "-同じものを選ぶ|",
                "-選択を解除|Esc",
            ]
        );
        assert_eq!(listing(&nothing).len(), listing(&EVERYTHING).len());
    }

    /// 項目の名前が、コマンドの説明（候補の一覧・リボン）の書き出しと同じ言葉であること。
    #[test]
    fn edit_commands_use_the_words_of_the_command_table() {
        for (name, label) in EDIT_COMMANDS {
            let spec = tools::lookup(name).expect("コマンドの表にある");
            assert_eq!(spec.name, *name, "正式名で書く");
            assert!(
                spec.summary.starts_with(&format!("{label}（")),
                "{name}: {label} / {}",
                spec.summary
            );
        }
    }

    /// 修飾キーだけでは閉じない。文字・キー・変換で閉じる。
    #[test]
    fn typing_closes_but_modifiers_alone_do_not() {
        use egui::{Event, ImeEvent, Key};
        let key = |key, pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        assert!(is_typing(&key(Key::A, true)));
        assert!(!is_typing(&key(Key::A, false)), "離しただけ");
        assert!(!is_typing(&key(Key::ControlLeft, true)));
        assert!(!is_typing(&key(Key::ShiftRight, true)));
        assert!(is_typing(&Event::Text("L".to_owned())));
        assert!(is_typing(&Event::Ime(ImeEvent::Commit("窓".to_owned()))));
        assert!(!is_typing(&Event::PointerMoved(egui::Pos2::ZERO)));
    }
}
