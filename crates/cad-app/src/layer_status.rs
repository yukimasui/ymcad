//! ステータスバーのレイヤの項目と、隠れているレイヤを出すメニュー（Issue #133、ADR-0071）。

use cad_core::Document;

use crate::session::layers::LayerAct;

fn id() -> egui::Id {
    egui::Id::new("hidden_layers")
}

/// 項目の文字。隠したことを忘れて「図形が無い」と思わないように、枚数を添える。
/// 長い順。幅が足りなければ、後ろのもので代える。
#[must_use]
pub fn texts(name: &str, hidden: usize) -> Vec<String> {
    let plain = format!("レイヤ {name}");
    if hidden == 0 {
        return vec![plain];
    }
    vec![format!("{plain}（{hidden} 枚を非表示）"), plain]
}

/// 開いている間の `Esc` を、メニューを閉じるのに使う。
///
/// **コマンドラインの `begin_frame` より前に呼ぶ**（実行中のコマンドを中断させない）。
pub fn close_on_escape(ctx: &egui::Context) {
    let is_open = egui::Popup::is_id_open(ctx, id());
    if is_open && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        egui::Popup::close_id(ctx, id());
    }
}

/// 名前の一覧の高さ [px]。12 枚ほど。収まらない分はスクロールする。
const LIST_HEIGHT: f32 = 280.0;
/// 名前の幅 [px]。長ければ省き、乗せると全体が出る。
const NAME_WIDTH: f32 = 220.0;

/// `anchor` を押すと出るメニュー。選んだ操作を返す。`isolated` … 絞る前の表示に戻せるか。
pub fn menu(anchor: &egui::Response, isolated: bool, doc: &Document) -> Option<LayerAct> {
    let shown = egui::Popup::menu(anchor).id(id()).show(|ui| {
        let button = |text: &str| egui::Button::new(text.to_owned()).sense(egui::Sense::CLICK);
        let mut chosen = None;
        if isolated && ui.add(button("絞る前の表示に戻す")).clicked() {
            chosen = Some(LayerAct::Restore);
        }
        if ui.add(button("レイヤをすべて表示")).clicked() {
            chosen = Some(LayerAct::ShowAll);
        }
        ui.separator();
        ui.weak("押したレイヤを表示");
        ui.set_max_width(NAME_WIDTH);
        // 低い窓でも、上の 2 行と見出しが画面に残るように。
        let room = ui.ctx().content_rect().height() - 160.0;
        let height = LIST_HEIGHT
            .min(room)
            .max(ui.spacing().interact_size.y * 3.0);
        // メニューの窓は、中身より低く作られることがあるので、下限も同じにする。
        let list = egui::ScrollArea::vertical()
            .max_height(height)
            .min_scrolled_height(height);
        list.show(ui, |ui| {
            for (layer, of) in doc.layers().iter().filter(|(_, layer)| !layer.visible) {
                let row = ui.add(button(&of.name).truncate());
                if row.on_hover_text(&of.name).clicked() {
                    chosen = Some(LayerAct::Show(layer));
                }
            }
        });
        chosen
    });
    shown.and_then(|shown| shown.inner)
}
