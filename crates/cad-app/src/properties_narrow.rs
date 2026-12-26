//! 選択の内訳から、1 つの種類だけを残す行（プロパティパネルの部品。Issue #119）。

use crate::properties::Kind;

/// 種類ごとの「〜だけ」のボタン。押された種類を返す。種類が 1 つなら絞る先が無いので、何も出さない。
#[must_use]
pub fn show(ui: &mut egui::Ui, kinds: &[(Kind, usize)], enabled: bool) -> Option<Kind> {
    if kinds.len() < 2 {
        return None;
    }
    let mut chosen = None;
    ui.add_enabled_ui(enabled, |ui| {
        ui.horizontal_wrapped(|ui| {
            for (kind, count) in kinds {
                let name = kind.label();
                let button = ui.small_button(format!("{name}だけ"));
                let hint = format!("{name} {count} 個を残し、ほかを選択から外す");
                if button.on_hover_text(hint).clicked() {
                    chosen = Some(*kind);
                }
            }
        });
    });
    chosen
}
