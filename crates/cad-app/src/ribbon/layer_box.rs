//! タブの行に出す、レイヤの切り替え（Issue #121、ADR-0059）。
//!
//! 何も選んでいなければ現在レイヤを、図形を選んでいればその図形のレイヤを出す。一覧から選ぶと、
//! 現在レイヤの切り替えか、選んだ図形の移動になる。ここは押されたものを返すだけで、図面は変えない。
//!
//! ボタンの並びではなくタブの行に置くのは、横スクロールで隠れず、どのタブからも押せるようにするため。

use cad_core::{Document, LayerId};

use super::{ribbon_triangle, CORNER};
use crate::layer_panel::paint_swatch;
use crate::properties::{layer_label, CommonLayer};
use crate::session::layers::{hidden_count, LayerAct};

/// 名前の欄の幅 [px]。狭い画面では縮める。
const BOX_WIDTHS: std::ops::RangeInclusive<f32> = 90.0..=200.0;
/// 一覧の、名前の幅と高さ [px]。
const NAME_WIDTH: f32 = 220.0;
const LIST_HEIGHT: f32 = 420.0;
const ROW_HEIGHT: f32 = 22.0;
const SWATCH: f32 = 14.0;
const CURRENT: &str = "現在レイヤ";
const CHOSEN: &str = "選んだ図形";
const MAKE_CURRENT: &str = "現在に";
/// 2 つ以上のレイヤにまたがるとき。
const SEVERAL: &str = crate::properties::MIXED_LAYER;

/// 欄に出しているもの。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// 現在レイヤ。
    Current,
    /// 選んでいる図形のレイヤと、図形の数。
    Chosen(CommonLayer, usize),
}

/// 押されたもの。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LayerPress {
    /// 現在レイヤにする。
    MakeCurrent(LayerId),
    /// 選んでいる図形を移す。
    MoveChosen(LayerId),
    /// 表示を切り替える。
    Show(LayerId, bool),
    /// ロックを切り替える。
    Lock(LayerId, bool),
    /// 図形のレイヤの操作（一覧の下のボタン）。
    Act(LayerAct),
}

/// 欄の ID。
fn list_id() -> egui::Id {
    egui::Id::new("ribbon_layers")
}

/// 欄と一覧とボタンを描く。`isolated` … レイヤを絞っていて、元の表示に戻せるか。
/// `reserved` … 右に続けて置くボタンの幅。
pub fn show(
    ui: &mut egui::Ui,
    doc: &Document,
    target: Target,
    isolated: bool,
    reserved: f32,
) -> Option<LayerPress> {
    let mut pressed = None;
    let layers = doc.layers();
    let (what, shown) = match target {
        Target::Current => (CURRENT, Some(layers.current())),
        Target::Chosen(CommonLayer::One(id), _) => (CHOSEN, Some(id)),
        Target::Chosen(CommonLayer::Mixed, _) => (CHOSEN, None),
    };
    ui.spacing_mut().item_spacing.x = 5.0;

    // 選び始めても欄が動かないように、どちらの言葉でも同じ幅にする。
    let measure = |text: &str| {
        let font = egui::TextStyle::Body.resolve(ui.style());
        ui.painter()
            .layout_no_wrap(text.to_owned(), font, egui::Color32::PLACEHOLDER)
            .size()
            .x
    };
    let word_width = measure(CURRENT).max(measure(CHOSEN)).ceil();
    let button_width = measure(MAKE_CURRENT) + ui.spacing().button_padding.x * 2.0;
    let word = egui::RichText::new(what);
    let word = match target {
        Target::Current => word,
        Target::Chosen(..) => word.color(ui.visuals().hyperlink_color),
    };
    let size = egui::vec2(word_width, ui.spacing().interact_size.y);
    ui.add_sized(size, egui::Label::new(word).selectable(false));

    let left = ui.available_width() - button_width - reserved - ui.spacing().item_spacing.x * 3.0;
    let width = left.clamp(*BOX_WIDTHS.start(), *BOX_WIDTHS.end());
    let response = layer_box(ui, doc, shown, width, what);
    let was_open = egui::Popup::is_id_open(ui.ctx(), list_id());
    let response = if was_open {
        response
    } else {
        response.on_hover_ui(|ui| {
            let name = shown.and_then(|id| layers.get(id)).map(layer_label);
            ui.label(name.as_deref().unwrap_or(SEVERAL));
            ui.weak(match target {
                Target::Current => {
                    "これから描く図形が入るレイヤ。押すと切り替えられます".to_owned()
                }
                Target::Chosen(_, count) => {
                    format!("選んだ {count} 個のレイヤ。押すと、ほかのレイヤへ移せます")
                }
            });
        })
    };
    egui::Popup::menu(&response)
        .id(list_id())
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            pressed = layer_list(ui, doc, target, shown);
            if let Some(act) = shape_tools(ui, doc, target, isolated) {
                pressed = Some(LayerPress::Act(act));
                ui.close();
            }
        });
    // Esc は一覧を閉じるだけにする（後で処理するコマンドラインが、実行中のコマンドを中断しない）。
    if was_open {
        ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
    }

    let refusal = match (target, shown) {
        (Target::Current, _) => {
            Some("図形を選んでから押すと、その図形のレイヤが現在レイヤになります")
        }
        (_, None) => Some("いくつものレイヤの図形を選んでいるので、決められません"),
        (_, Some(id)) if id == layers.current() => Some("もう現在レイヤです"),
        _ => None,
    };
    let button = egui::Button::new(MAKE_CURRENT).sense(egui::Sense::CLICK);
    let button = ui.add_enabled(refusal.is_none(), button);
    if button.clicked() {
        pressed = shown.map(LayerPress::MakeCurrent);
    }
    match refusal {
        Some(why) => button.on_disabled_hover_text(why),
        None => button.on_hover_text("選んだ図形のレイヤを、現在レイヤにします"),
    };
    pressed
}

/// 一覧の下の、名前を探さずに図形からレイヤを操作するボタン（ADR-0071）。
///
/// 図形を選んでいなければ、押した後に図形を指してもらう。
fn shape_tools(
    ui: &mut egui::Ui,
    doc: &Document,
    target: Target,
    isolated: bool,
) -> Option<LayerAct> {
    let mut pressed = None;
    ui.separator();
    ui.weak(match target {
        Target::Current => "クリックした図形のレイヤ",
        Target::Chosen(..) => "選んだ図形のレイヤ",
    });
    // 一覧の中の部品は地が透明なので、押せるものと分かるように、ふだんのボタンの地に戻す。
    let filled = ui.ctx().global_style().visuals.widgets.inactive;
    let mut row = |ui: &mut egui::Ui, buttons: &[(LayerAct, &str, &str, Option<&str>)]| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.visuals_mut().widgets.inactive = filled;
            for (act, text, tip, refusal) in buttons {
                let button = egui::Button::new(*text).sense(egui::Sense::CLICK);
                let button = ui.add_enabled(refusal.is_none(), button);
                if button
                    .on_hover_text(*tip)
                    .on_disabled_hover_text(refusal.unwrap_or_default())
                    .clicked()
                {
                    pressed = Some(*act);
                }
            }
        });
    };
    let isolate_tip = match target {
        Target::Current => "図形を選んで Enter を押すと、ほかのレイヤを隠します（LAYISO）",
        Target::Chosen(..) => "ほかのレイヤを隠します（LAYISO）",
    };
    let locked = doc.layers().iter().any(|(_, l)| l.locked && l.visible);
    let no_locked = (!locked).then_some("表示しているレイヤに、ロックしたものはありません");
    let none_hidden = (hidden_count(doc) == 0).then_some("隠れているレイヤはありません");
    let not_isolated = (!isolated).then_some("レイヤの表示は絞っていません");
    let of_shape = [
        (LayerAct::Isolate, "これだけ表示", isolate_tip, None),
        (LayerAct::Hide, "隠す", "続けて何枚でも（LAYOFF）", None),
        (
            LayerAct::Lock,
            "ロック",
            "選べない・変えられないようにします（LAYLCK）",
            None,
        ),
        (
            LayerAct::Unlock,
            "ロックを外す",
            "ロック中の図形をクリックします（LAYULK）",
            no_locked,
        ),
    ];
    row(ui, &of_shape);
    let all = (
        LayerAct::ShowAll,
        "すべて表示",
        "隠れているレイヤを全部出します（LAYON）",
        none_hidden,
    );
    let back = (
        LayerAct::Restore,
        "絞る前に戻す",
        "絞る前の表示に戻します（LAYISO）",
        not_isolated,
    );
    row(ui, &[all, back]);
    pressed
}

/// 色の見本と名前の欄。`shown` が無ければ、2 つ以上のレイヤにまたがる。
fn layer_box(
    ui: &mut egui::Ui,
    doc: &Document,
    shown: Option<LayerId>,
    width: f32,
    what: &str,
) -> egui::Response {
    let size = egui::vec2(width, ui.spacing().interact_size.y + 2.0);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::CLICK);
    let layer = shown.and_then(|id| doc.layers().get(id));
    let name = layer.map_or_else(|| SEVERAL.to_owned(), layer_label);
    let is_open = egui::Popup::is_id_open(ui.ctx(), list_id());
    let widgets = &ui.visuals().widgets;
    let look = if response.hovered() || is_open {
        &widgets.hovered
    } else {
        &widgets.inactive
    };
    let stroke = egui::Stroke::new(1.0, widgets.noninteractive.bg_stroke.color);
    let painter = ui.painter();
    painter.rect(
        rect,
        CORNER,
        look.weak_bg_fill,
        stroke,
        egui::StrokeKind::Inside,
    );
    let mut x = rect.left() + 5.0;
    if let Some(layer) = layer {
        let at = egui::pos2(x, rect.center().y - SWATCH / 2.0);
        let swatch = egui::Rect::from_min_size(at, egui::Vec2::splat(SWATCH));
        paint_swatch(ui, swatch, layer.color);
        x = swatch.right() + 5.0;
    }
    let right = rect.right() - 18.0;
    let color = look.fg_stroke.color;
    let galley = egui::WidgetText::from(name.as_str()).into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        right - x,
        egui::TextStyle::Button,
    );
    let at = egui::pos2(x, rect.center().y - galley.size().y / 2.0);
    painter.galley(at, galley, color);
    ribbon_triangle(
        painter,
        egui::pos2(rect.right() - 9.0, rect.center().y),
        color,
    );
    let label = format!("{what}: {name}");
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &label));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// レイヤの一覧。名前を押すと閉じる。表示とロックは続けて切り替えられるように、押しても閉じない。
fn layer_list(
    ui: &mut egui::Ui,
    doc: &Document,
    target: Target,
    shown: Option<LayerId>,
) -> Option<LayerPress> {
    let mut pressed = None;
    // 欄の左の文字と同じ色にして、替わるのがどちらかを、選ぶ前にもう一度伝える。
    match target {
        Target::Current => ui.weak("これから描くレイヤ"),
        Target::Chosen(_, count) => {
            let color = ui.visuals().hyperlink_color;
            ui.colored_label(color, format!("選んだ {count} 個を移すレイヤ"))
        }
    };
    ui.separator();
    let room = ui.ctx().content_rect().height() - 160.0;
    let height = LIST_HEIGHT.min(room).max(ROW_HEIGHT * 3.0);
    // 一覧の窓は、中身より低く作られることがあるので、下限も同じにする。
    let area = egui::ScrollArea::vertical()
        .max_height(height)
        .min_scrolled_height(height);
    area.show(ui, |ui| {
        ui.spacing_mut().item_spacing = egui::vec2(4.0, 1.0);
        // 行の部品を、同じ高さの真ん中にそろえる。
        ui.spacing_mut().interact_size.y = ROW_HEIGHT;
        for (id, layer) in doc.layers().iter() {
            ui.horizontal(|ui| {
                let mut visible = layer.visible;
                let tip = format!("{}: 表示 / 非表示", layer.name);
                if ui.checkbox(&mut visible, "").on_hover_text(tip).changed() {
                    pressed = Some(LayerPress::Show(id, visible));
                }
                let lock = if layer.locked { "🔒" } else { "🔓" };
                let lock = egui::Button::new(lock).sense(egui::Sense::CLICK);
                let tip = format!("{}: ロック / 解除", layer.name);
                if ui.add(lock).on_hover_text(tip).clicked() {
                    pressed = Some(LayerPress::Lock(id, !layer.locked));
                }
                let square = egui::Vec2::splat(SWATCH);
                let (rect, _) = ui.allocate_exact_size(square, egui::Sense::hover());
                paint_swatch(ui, rect, layer.color);
                let text = egui::RichText::new(&layer.name);
                // 描いても見えない・選べないレイヤだと、選ぶ前に分かるように。
                let text = if layer.visible && !layer.locked {
                    text
                } else {
                    text.weak()
                };
                // 後ろに伸びる空きを足すと、名前が左に寄る。
                let name = egui::Button::selectable(shown == Some(id), (text, egui::Atom::grow()))
                    .sense(egui::Sense::CLICK)
                    .truncate();
                let name = ui.add_sized([NAME_WIDTH, ROW_HEIGHT], name);
                if name.on_hover_text(layer_label(layer)).clicked() {
                    // いまのレイヤを選び直しても何もしない（履歴に空の操作を積まない）。
                    pressed = (shown != Some(id)).then_some(match target {
                        Target::Current => LayerPress::MakeCurrent(id),
                        Target::Chosen(..) => LayerPress::MoveChosen(id),
                    });
                    ui.close();
                }
            });
        }
    });
    pressed
}
