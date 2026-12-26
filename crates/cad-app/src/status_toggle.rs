//! ステータスバーの、クリックで切り替える部品（`OSNAP` `ORTHO` など）の見せ方。

/// 押せる文字。乗せると地が明るくなり、指のカーソルになる。
///
/// 地が変わらないと、ただの表示（座標やレイヤ）と見分けがつかない（Issue #121）。
pub fn show(ui: &mut egui::Ui, text: egui::RichText) -> egui::Response {
    // 地は文字の下に敷くので、先に場所だけ取っておく。
    let ground = ui.painter().add(egui::Shape::Noop);
    // 文字は選ばせない（選べると、乗せたときに I ビームになる）。
    let label = egui::Label::new(text)
        .selectable(false)
        .sense(egui::Sense::click());
    let response = ui.add(label);
    let look = if response.is_pointer_button_down_on() {
        &ui.visuals().widgets.active
    } else {
        &ui.visuals().widgets.hovered
    };
    if response.hovered() {
        let rect = response.rect.expand2(egui::vec2(4.0, 2.0));
        let fill = egui::Shape::rect_filled(rect, 3.0, look.weak_bg_fill);
        ui.painter().set(ground, fill);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// これより狭いウィンドウでは、切り替え部品を詰めて並べる [px]。レイヤと選択の数を押し出さない。
const NARROW: f32 = 1040.0;
/// そのときの、部品の間の幅 [px]。
pub const NARROW_GAP: f32 = 5.0;

/// 切り替え部品を詰めて並べる幅か。
pub fn is_narrow(ui: &egui::Ui) -> bool {
    ui.ctx().content_rect().width() < NARROW
}

/// 切り替え部品の間の区切り線。狭ければ引かない。
pub fn separator(ui: &mut egui::Ui) {
    if !is_narrow(ui) {
        ui.separator();
    }
}
