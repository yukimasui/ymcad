//! ステータスバーの `OSNAP` から出す、スナップの種類の一覧（Issue #117、ADR-0055）。
//!
//! 続けていくつも切り替えられるように、押しても閉じない。閉じるのは、外のクリックと `Esc`。
//! 外を押したクリックは作図領域へ渡らない（`CadApp::press_is_spent`）。

use cad_core::snap::{SnapKind, SnapModes};

use crate::render;
use crate::session::AimChoice;
use crate::snap::{SnapOnce, SnapStatus};

/// 1 行の大きさ [px]。
const ROW: egui::Vec2 = egui::vec2(176.0, 24.0);
/// ▼ のボタンの幅 [px]。
pub const BUTTON_WIDTH: f32 = 14.0;
/// チェックの四角の一辺 [px]。
const CHECK_PX: f32 = 12.0;

/// 開け閉めする、利用者の操作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Toggle {
    /// 開く（`OSNAP` の右クリック）。
    Open,
    /// 開いていれば閉じ、閉じていれば開く（▼）。
    Flip,
}

fn id() -> egui::Id {
    egui::Id::new("osnap_kinds")
}

/// 開いている間の `Esc` を、一覧を閉じるのに使う。
///
/// **コマンドラインの `begin_frame` より前に呼ぶ**（実行中のコマンドを中断させない）。
pub fn close_on_escape(ctx: &egui::Context) {
    let is_open = egui::Popup::is_id_open(ctx, id());
    if is_open && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        egui::Popup::close_id(ctx, id());
    }
}

/// 一覧を開く ▼。
pub fn button(ui: &mut egui::Ui) -> egui::Response {
    let size = egui::vec2(BUTTON_WIDTH, ui.spacing().interact_size.y);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::CLICK);
    let visuals = ui.style().interact(&response);
    if response.hovered() || egui::Popup::is_id_open(ui.ctx(), id()) {
        ui.painter().rect_filled(rect, 3.0, visuals.bg_fill);
    }
    // ▼ はフォントに無いことがあるので描く。
    let c = rect.center();
    ui.painter().add(egui::Shape::convex_polygon(
        vec![
            c + egui::vec2(-4.0, -2.0),
            c + egui::vec2(4.0, -2.0),
            c + egui::vec2(0.0, 3.0),
        ],
        visuals.fg_stroke.color,
        egui::Stroke::NONE,
    ));
    const NAME: &str = "スナップの種類を選ぶ";
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, NAME));
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(NAME)
}

/// 開いていれば `anchor` のそばに描き、変わった設定を返す。
pub fn show(
    anchor: &egui::Response,
    toggle: Option<Toggle>,
    mut modes: SnapModes,
    status: SnapStatus,
) -> Option<SnapModes> {
    let before = modes;
    let set = toggle.map(|t| match t {
        Toggle::Open => egui::SetOpenCommand::Bool(true),
        Toggle::Flip => egui::SetOpenCommand::Toggle,
    });
    egui::Popup::menu(anchor)
        .id(id())
        .open_memory(set)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            // 行のあいだに、押しても何も起きない隙間を作らない。
            ui.spacing_mut().item_spacing.y = 0.0;
            let note = match status {
                SnapStatus::On => None,
                SnapStatus::Off => Some("OSNAP がオフの間は効きません"),
                SnapStatus::NoKinds => Some("全部オフなので、吸い付きません"),
            };
            if let Some(note) = note {
                ui.weak(note);
                ui.separator();
            }
            for kind in SnapKind::all() {
                if row(ui, kind, modes.is_enabled(kind)) {
                    modes.set(kind, !modes.is_enabled(kind));
                }
            }
            ui.separator();
            // キーボードのフォーカスはコマンドラインに置いておく（ADR-0037）。
            let button = |text| {
                egui::Button::new(text)
                    .sense(egui::Sense::CLICK)
                    .min_size(ROW)
            };
            if ui.add(button("全部オン")).clicked() {
                modes = SnapModes::all();
            }
            if ui.add(button("既定に戻す")).clicked() {
                modes = SnapModes::default();
            }
        });
    (modes != before).then_some(modes)
}

/// 種類 1 つの行: チェック・作図領域に出る印・名前・打つ言葉。押されたら真。
fn row(ui: &mut egui::Ui, kind: SnapKind, on: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(ROW, egui::Sense::CLICK);
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, on, kind.label())
    });
    let visuals = *ui.style().interact(&response);
    let weak = ui.visuals().weak_text_color();
    let painter = ui.painter();
    if response.hovered() {
        painter.rect_filled(rect, 3.0, visuals.weak_bg_fill);
    }
    let at = |x: f32| egui::pos2(rect.left() + x, rect.center().y);
    let text_color = if on { visuals.text_color() } else { weak };

    let check = egui::Rect::from_center_size(at(12.0), egui::Vec2::splat(CHECK_PX));
    let outline = egui::Stroke::new(1.0, weak);
    painter.rect_stroke(check, 2.0, outline, egui::StrokeKind::Middle);
    if on {
        let c = check.center();
        let tick = [(-3.5, 0.0), (-1.0, 3.0), (4.0, -3.5)].map(|(x, y)| c + egui::vec2(x, y));
        painter.line(tick.to_vec(), egui::Stroke::new(1.8, render::ON_COLOR));
    }
    let mark = if on { render::ON_COLOR } else { weak };
    render::draw_snap_symbol(painter, at(34.0), kind, mark);
    let font = egui::TextStyle::Button.resolve(ui.style());
    painter.text(
        at(50.0),
        egui::Align2::LEFT_CENTER,
        kind.label(),
        font.clone(),
        text_color,
    );
    painter.text(
        egui::pos2(rect.right() - 8.0, rect.center().y),
        egui::Align2::RIGHT_CENTER,
        AimChoice::Once(SnapOnce::Only(kind)).word(),
        font,
        weak,
    );
    response.clicked()
}
