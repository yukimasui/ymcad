//! プロパティパネルの、寸法だけの項目（矢印の形・文字の位置・値の書き方。Issue #9、ADR-0068・0090）。
//!
//! 文字の欄は `properties_text.rs`、数値の項目は `properties_panel.rs` が出す。どれも、選んでいる寸法を
//! 全部まとめて変える（1 回の操作 = Undo 1 回）。

use cad_core::dimension::{ArrowShape, TextPlace};
use cad_core::{Command, Dimension, Document, EntityId, Geometry};

use crate::properties_text::{change_all, common, MIXED};

/// 矢印の形・文字の位置・値の書き方の行を、表の中に描く。
pub fn show_rows(
    ui: &mut egui::Ui,
    doc: &Document,
    ids: &[EntityId],
    editable: bool,
    commands: &mut Vec<Box<dyn Command>>,
) {
    // 見た目を選び替えるだけでは、寸法は成り立たなくならない。長さ 0 につぶれた寸法だけは断られ、
    // 変わらない。
    let mut change = |edit: &dyn Fn(&mut Dimension)| {
        let command = change_all(doc, ids, |geom| {
            if let Geometry::Dimension(d) = geom {
                edit(d);
            }
        });
        commands.extend(command.ok().flatten());
    };

    ui.add(egui::Label::new("矢印").selectable(false));
    let current = common(doc, ids, |g| Some(dimension(g)?.style.arrow));
    ui.add_enabled_ui(editable, |ui| {
        egui::ComboBox::from_id_salt("properties_dimension_arrow")
            .selected_text(current.map_or(MIXED, ArrowShape::label))
            .show_ui(ui, |ui| {
                for arrow in ArrowShape::ALL {
                    let is_current = current == Some(arrow);
                    if ui.selectable_label(is_current, arrow.label()).clicked() {
                        change(&|d| d.style.arrow = arrow);
                    }
                }
            });
    });
    ui.end_row();

    ui.add(egui::Label::new("文字の位置").selectable(false));
    let current = common(doc, ids, |g| Some(dimension(g)?.style.text_place));
    ui.add_enabled_ui(editable, |ui| {
        egui::ComboBox::from_id_salt("properties_dimension_text_place")
            .selected_text(current.map_or(MIXED, TextPlace::label))
            .show_ui(ui, |ui| {
                for place in TextPlace::ALL {
                    let is_current = current == Some(place);
                    if ui.selectable_label(is_current, place.label()).clicked() {
                        change(&|d| d.style.text_place = place);
                    }
                }
            });
    });
    ui.end_row();

    let trims = common(doc, ids, |g| Some(dimension(g)?.style.trim_zeros));
    if let Some(on) = check(ui, "末尾の 0", "消す", trims, editable) {
        change(&|d| d.style.trim_zeros = on);
    }
    let commas = common(doc, ids, |g| Some(dimension(g)?.style.thousands));
    if let Some(on) = check(ui, "桁区切り", "付ける", commas, editable) {
        change(&|d| d.style.thousands = on);
    }

    let is_moved = |g: &Geometry| dimension(g).is_some_and(|d| d.text_at.is_some());
    let entities = ids.iter().filter_map(|id| doc.entities().get(*id));
    if entities.into_iter().any(|e| is_moved(&e.geom)) {
        ui.add(egui::Label::new("動かした文字").selectable(false));
        let button = ui.add_enabled(editable, egui::Button::new("元に戻す"));
        if button
            .on_hover_text("動かした文字を、決まりどおりの場所に戻します")
            .clicked()
        {
            change(&|d| d.text_at = None);
        }
        ui.end_row();
    }
}

/// はい・いいえの行。押したら、そろえる値を返す。`value` が `None` なら、値がそろっていない。
fn check(
    ui: &mut egui::Ui,
    label: &str,
    yes: &str,
    value: Option<bool>,
    editable: bool,
) -> Option<bool> {
    ui.add(egui::Label::new(label).selectable(false));
    let mut on = value.unwrap_or(false);
    let mixed = egui::Checkbox::new(&mut on, yes).indeterminate(value.is_none());
    let response = ui.add_enabled(editable, mixed);
    ui.end_row();
    response.changed().then_some(on)
}

fn dimension(geom: &Geometry) -> Option<&Dimension> {
    match geom {
        Geometry::Dimension(d) => Some(d),
        _ => None,
    }
}
