//! ステータスバーのレイヤの項目と、隠れているレイヤを出すメニュー（Issue #133、ADR-0071）。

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

/// `anchor` を押すと出るメニュー。選んだ操作を返す。`isolated` … 絞る前の表示に戻せるか。
pub fn menu(anchor: &egui::Response, isolated: bool) -> Option<LayerAct> {
    let shown = egui::Popup::menu(anchor).id(id()).show(|ui| {
        let row = |ui: &mut egui::Ui, text: &str| {
            let button = egui::Button::new(text).sense(egui::Sense::CLICK);
            ui.add(button).clicked()
        };
        if isolated && row(ui, "絞る前の表示に戻す") {
            return Some(LayerAct::Restore);
        }
        row(ui, "レイヤをすべて表示").then_some(LayerAct::ShowAll)
    });
    shown.and_then(|shown| shown.inner)
}
