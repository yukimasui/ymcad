//! 塗りの模様を選ぶ欄（`HATCH`、Issue #127 段階 2、ADR-0062）。
//!
//! `HATCH` の間だけ、作図領域の上の端に出る。模様は絵で選び、角度と間隔は数値の欄で変える。変えた値は
//! `Session` の覚えている模様に入れるだけで、図面は変えない。欄を使っている間も、最後に
//! 指していた所の仮の塗りを出しておき、変えた結果がその場で見えるようにする。

use cad_core::geom::tolerance::wrap_signed;
use cad_core::geom::Point2;
use egui::Key;

use crate::hatch_patterns::{HatchPattern, HatchSettings};
use crate::properties_edit::display_deg;
use crate::render;
use crate::session::Session;
use crate::text_editor::{self, Ime};

/// 見本 1 つの大きさ [px]。
pub const SAMPLE: egui::Vec2 = egui::vec2(42.0, 32.0);
/// 狭い画面での、見本のいちばん小さい幅。
const MIN_SAMPLE_WIDTH: f32 = 21.0;
/// 模様の名前と、角度・間隔の欄の幅。
const VALUES_WIDTH: f32 = 270.0;
/// 見本の間 [px]。
const SAMPLE_GAP: f32 = 4.0;
/// 作図領域の端との間 [px]。
const MARGIN: f32 = 8.0;
/// 数値の欄の幅 [px]。
const FIELD_WIDTH: f32 = 52.0;
/// 角度のドラッグの速さ [度/px]。
const ANGLE_STEP: f64 = 0.5;
/// 間隔のドラッグの速さ（値に対する割合）。
const SPACING_STEP: f64 = 0.01;

/// 欄の状態。
#[derive(Debug, Default)]
pub struct HatchBar {
    /// 前のフレームに描いた場所。出していなければ `None`。
    rect: Option<egui::Rect>,
    /// 数値の欄を打っているか、ドラッグしているか。
    in_values: bool,
    is_composing: bool,
    /// 数値の欄を使い始める前の設定。`Esc` で戻す。
    before: Option<HatchSettings>,
    /// 設定を戻し続ける残りのフレーム数。`DragValue` は `Esc` の次のフレームで打ちかけを値にする
    /// （ADR-0041）。
    reverting: u8,
    /// 最後にカーソルが作図領域にあったときの位置。
    last_point: Option<Point2>,
}

impl HatchBar {
    /// フレームの最初（ほかの誰もキーを見ていないうち）に呼ぶ。
    pub fn begin_frame(&mut self, ctx: &egui::Context) {
        if !self.in_values {
            self.is_composing = false;
            return;
        }
        let ime = ctx.input(|i| Ime::read(&i.events, self.is_composing));
        self.is_composing = ime.is_composing;
        if ime.has_keys {
            // 変換を決めた・やめたキーで、数値の欄を閉じない。
            let is_taken = |e: &egui::Event| {
                matches!(
                    e,
                    egui::Event::Key {
                        key: Key::Enter | Key::Escape,
                        pressed: true,
                        ..
                    }
                )
            };
            ctx.input_mut(|i| i.events.retain(|e| !is_taken(e)));
        } else if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.reverting = 3;
        }
    }

    /// 仮の塗りを出す位置。欄を使っている間は、最後に指していた所のままにする。
    pub fn point_for_preview(
        &mut self,
        cursor: Option<Point2>,
        ctx: &egui::Context,
        session: &Session,
    ) -> Option<Point2> {
        if !session.uses_hatch_pattern() {
            self.last_point = None;
            return cursor;
        }
        if cursor.is_some() {
            self.last_point = cursor;
            return cursor;
        }
        let pointer = ctx.input(|i| i.pointer.latest_pos());
        let is_over = self.rect.zip(pointer).is_some_and(|(r, p)| r.contains(p));
        self.last_point.filter(|_| is_over || self.in_values)
    }

    /// 欄を描く。作図領域を描いた後に呼ぶ。
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        session: &mut Session,
        canvas: egui::Rect,
        modal: bool,
    ) {
        if !session.uses_hatch_pattern() {
            *self = Self::default();
            return;
        }
        let px_len = session.px_len();
        let hatch = session.hatch_settings_mut();
        let was = *hatch;
        let id = egui::Id::new("hatch_bar");
        let area = || {
            egui::Area::new(id)
                .order(egui::Order::Middle)
                .fixed_pos(canvas.min + egui::Vec2::splat(MARGIN))
                .constrain_to(canvas)
                .fade_in(false)
        };
        // 初めて出す `Area` は、大きさを測るために 1 フレーム見えない。空で済ませておく。
        if egui::AreaState::load(ctx, id).is_none() {
            area().show(ctx, |_| {});
        }
        let mut in_values = false;
        let shown = area().show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                let padding = egui::Frame::popup(ui.style()).total_margin().sum().x;
                let width = canvas.width() - 2.0 * MARGIN - padding;
                ui.set_max_width(width);
                let size = sample_size(width);
                ui.add_enabled_ui(!modal, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = egui::Vec2::splat(SAMPLE_GAP);
                        let picked = samples(ui, Some(hatch.pattern), size);
                        if let Some(pattern) = picked {
                            hatch.pick(pattern);
                        }
                        ui.add_space(SAMPLE_GAP);
                        in_values = values(ui, hatch, px_len, size.y);
                    });
                });
            });
        });
        self.rect = Some(shown.response.rect);
        self.in_values = in_values;
        if self.is_composing {
            // egui は `Esc` で、だれにも聞かずにフォーカスを外す。変換をやめる `Esc` では外させない。
            let filter = egui::EventFilter {
                escape: true,
                ..egui::EventFilter::default()
            };
            ctx.memory_mut(|m| {
                if let Some(field) = m.focused() {
                    m.set_focus_lock_filter(field, filter);
                }
            });
        }
        if self.reverting > 0 {
            self.reverting -= 1;
            *hatch = self.before.unwrap_or(*hatch);
        } else if !in_values {
            self.before = Some(*hatch);
        }
        if *hatch != was {
            // 仮の塗りは、もう描き終えた作図領域にある。
            ctx.request_repaint();
        }
    }
}

/// 欄の幅が `width` のときの、見本の大きさ。狭い画面では縮めて、1 行に収める（2 行になると図面が隠れる）。
fn sample_size(width: f32) -> egui::Vec2 {
    let count = f32::from(u8::try_from(HatchPattern::ALL.len()).unwrap_or(u8::MAX));
    let each = (width - VALUES_WIDTH - 3.0 * SAMPLE_GAP) / count - SAMPLE_GAP;
    let fitting = each.floor().clamp(MIN_SAMPLE_WIDTH, SAMPLE.x);
    SAMPLE * (fitting / SAMPLE.x)
}

/// 模様の名前と、角度・間隔の欄。使っている途中かを返す。
fn values(ui: &mut egui::Ui, hatch: &mut HatchSettings, px_len: f64, height: f32) -> bool {
    let mut in_use = false;
    // 折り返すときは、ひとまとまりで次の行へ送る。
    ui.allocate_ui_with_layout(
        egui::vec2(VALUES_WIDTH, height),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_min_height(height);
            ui.spacing_mut().interact_size.x = FIELD_WIDTH;
            ui.add_sized(
                [72.0, 18.0],
                egui::Label::new(egui::RichText::new(hatch.pattern.name()).strong())
                    .selectable(false),
            );
            if hatch.pattern == HatchPattern::Solid {
                return;
            }
            let mut value =
                |ui: &mut egui::Ui, name: &str, hint: &str, drag: egui::DragValue<'_>| {
                    ui.add(egui::Label::new(name).selectable(false));
                    let response = ui.add(drag);
                    in_use |= response.has_focus() || response.dragged();
                    response.on_hover_text(hint);
                };
            let mut angle = hatch.angle_now();
            let to_rad = |deg: f64| deg.is_finite().then(|| wrap_signed(deg.to_radians()));
            let drag = text_editor::number(&mut angle, display_deg, to_rad)
                .speed(ANGLE_STEP)
                .suffix("°");
            let hint = "模様の線の向き。左右のドラッグでも変えられます";
            value(ui, "角度", hint, drag);
            if angle.total_cmp(&hatch.angle_now()).is_ne() {
                hatch.angle = Some(angle);
            }

            let shown = hatch.spacing_now(px_len);
            let mut spacing = shown;
            let positive = |v: f64| Some(v).filter(|v| *v > 0.0 && v.is_finite());
            let drag =
                text_editor::number(&mut spacing, |v| v, positive).speed(shown * SPACING_STEP);
            let hint = "模様の線の間隔（図面の長さ）。左右のドラッグでも変えられます";
            value(ui, "間隔", hint, drag);
            if spacing.total_cmp(&shown).is_ne() {
                hatch.set_spacing(spacing);
            }
        },
    );
    in_use
}

/// 模様の見本を並べる。押した模様を返す。`current` … いまの模様（表に無い・いくつも混ざっていれば `None`）。
pub fn samples(
    ui: &mut egui::Ui,
    current: Option<HatchPattern>,
    size: egui::Vec2,
) -> Option<HatchPattern> {
    let mut picked = None;
    for pattern in HatchPattern::ALL {
        let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
        let response = response.on_hover_text(pattern.name());
        let is_chosen = current == Some(pattern);
        response.widget_info(|| {
            let role = egui::WidgetType::RadioButton;
            let name = format!("模様 {}", pattern.name());
            egui::WidgetInfo::selected(role, ui.is_enabled(), is_chosen, name)
        });
        if response.clicked() {
            picked = Some(pattern);
        }
        let visuals = ui.visuals();
        let is_hot = is_chosen || response.hovered();
        let mut ink = visuals.widgets.inactive.fg_stroke.color;
        if is_hot {
            ink = visuals.strong_text_color();
        }
        if !ui.is_enabled() {
            ink = ink.gamma_multiply(0.5);
        }
        let painter = ui.painter();
        painter.rect_filled(rect, 2.0, visuals.extreme_bg_color);
        render::draw_hatch_sample(painter, rect.shrink(1.0), pattern, ink);
        let edge = if is_chosen {
            egui::Stroke::new(2.0, visuals.selection.stroke.color)
        } else {
            egui::Stroke::new(1.0, ink.gamma_multiply(0.5))
        };
        painter.rect_stroke(rect, 2.0, edge, egui::StrokeKind::Inside);
    }
    picked
}
