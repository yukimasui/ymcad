//! 画面右の 1 列に積むパネル（レイヤ・コンポーネント・プロパティ）の並べ方（Issue #121、ADR-0059）。
//!
//! 幅は 1 つで、左の境目をドラッグして変える。高さは中身に合わせ、足りなければ分け合う。
//! パネルの間の境目をドラッグすると、その高さを覚える。見出しを押すとたたみ、× で閉じる。
//!
//! 中身を描くのと、パネルを開け閉めするのは呼び出し側（`app/side_panels.rs`）。ここは場所を決めて、
//! 見出しと境目を描く。

use std::ops::RangeInclusive;

/// 列の幅 [px]。既定・選べる範囲。
pub const DEFAULT_WIDTH: f32 = 300.0;
pub const WIDTHS: RangeInclusive<f32> = 240.0..=640.0;
/// 覚える高さとして受け付ける範囲 [px]。
pub const HEIGHTS: RangeInclusive<f32> = 1.0..=10_000.0;
/// 列をいくら広げても、作図領域に残す幅 [px]。狭い画面では、列の最小の幅を先に取る。
pub const MIN_CANVAS_WIDTH: f32 = 400.0;

/// 見出しの高さ [px]。
const HEADER_HEIGHT: f32 = 24.0;
/// パネルの間のすき間 [px]。境目のつまみになる。
const GAP: f32 = 7.0;
/// 列の左右の余白 [px]。左の余白は、幅を変えるつまみになる。
const MARGIN: f32 = 7.0;
/// 開いているパネルの中身に、必ず残す高さ [px]（およそ 3 行）。
const MIN_BODY: f32 = 74.0;
/// 見出しの × の幅 [px]。
const CLOSE_WIDTH: f32 = 24.0;

/// 列に積むパネル。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Layers,
    Components,
    Properties,
}

impl Part {
    /// 上から並ぶ順。
    ///
    /// プロパティは図形を選ぶたびに中身の高さが変わるので、いちばん下に置く。上に置くと、選ぶたびに
    /// 下のパネルが動く。
    pub const ALL: [Self; 3] = [Self::Layers, Self::Components, Self::Properties];

    pub fn title(self) -> &'static str {
        match self {
            Self::Layers => "レイヤ",
            Self::Components => "コンポーネント",
            Self::Properties => "プロパティ",
        }
    }
}

/// パネル 1 枚の、覚える見せ方。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PartLayout {
    /// 見出しだけにしているか。
    pub folded: bool,
    /// 境目をドラッグして決めた、中身の高さ [px]。`None` は中身に合わせる。
    pub height: Option<f32>,
}

/// 列の、覚える見せ方。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SideLayout {
    pub width: f32,
    pub layers: PartLayout,
    pub components: PartLayout,
    pub properties: PartLayout,
}

impl Default for SideLayout {
    fn default() -> Self {
        Self {
            width: DEFAULT_WIDTH,
            layers: PartLayout::default(),
            components: PartLayout::default(),
            properties: PartLayout::default(),
        }
    }
}

impl SideLayout {
    fn part(&self, part: Part) -> &PartLayout {
        match part {
            Part::Layers => &self.layers,
            Part::Components => &self.components,
            Part::Properties => &self.properties,
        }
    }

    fn part_mut(&mut self, part: Part) -> &mut PartLayout {
        match part {
            Part::Layers => &mut self.layers,
            Part::Components => &mut self.components,
            Part::Properties => &mut self.properties,
        }
    }

    /// 横幅 `room` の所に出す列の幅。覚えている幅は変えない。
    fn width_in(&self, room: f32) -> f32 {
        self.width.min(widest(room))
    }
}

/// 横幅 `room` の所で、列を広げられる幅。
fn widest(room: f32) -> f32 {
    (room - MIN_CANVAS_WIDTH).clamp(*WIDTHS.start(), *WIDTHS.end())
}

/// 中身の高さの割り当てに要ること。
#[derive(Clone, Copy, Debug)]
struct Want {
    /// 中身が全部見える高さ [px]。
    natural: f32,
    /// 利用者が決めた高さ [px]。
    fixed: Option<f32>,
}

/// `most` を上限に、`room` を分ける。小さいものは要るだけ取り、残りを等分する。
fn share(most: &[f32], room: f32) -> Vec<f32> {
    let mut order: Vec<usize> = (0..most.len()).collect();
    order.sort_by(|a, b| most[*a].total_cmp(&most[*b]));
    let mut given = vec![0.0; most.len()];
    let mut left = room.max(0.0);
    let mut waiting = f32::from(u16::try_from(most.len()).unwrap_or(u16::MAX));
    for i in order {
        given[i] = most[i].min(left / waiting);
        left -= given[i];
        waiting -= 1.0;
    }
    given
}

/// 開いているパネルの中身の高さを決める。`fill` なら、いちばん下が残りを埋めて合計が `room` ちょうどになる。
///
/// まずどれにも [`MIN_BODY`] を残し、利用者が決めた高さを先に、残りを中身に合わせるものへ分ける。
fn body_heights(wants: &[Want], room: f32, fill: bool) -> Vec<f32> {
    let wanted = |w: &Want| w.fixed.unwrap_or(w.natural).max(MIN_BODY);
    let mut heights = share(&vec![MIN_BODY; wants.len()], room);
    for is_fixed in [true, false] {
        let extra: Vec<f32> = wants
            .iter()
            .map(|w| {
                if w.fixed.is_some() == is_fixed {
                    wanted(w) - MIN_BODY
                } else {
                    0.0
                }
            })
            .collect();
        let left = room - heights.iter().sum::<f32>();
        for (height, more) in heights.iter_mut().zip(share(&extra, left)) {
            *height += more;
        }
    }
    let left = room - heights.iter().sum::<f32>();
    if let Some(last) = heights.last_mut().filter(|_| fill) {
        *last += left.max(0.0);
    }
    heights
}

/// 見出しか × を押した。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    /// たたむ・開く。
    Fold,
    Close,
}

/// 境目を押したときの様子。
#[derive(Clone, Copy, Debug)]
enum Drag {
    Width {
        from: f32,
        shown: f32,
        kept: f32,
    },
    /// `above` と、その下で開いている `below` の境目。
    Height {
        above: Part,
        below: Part,
        from: f32,
        shown: (f32, f32),
        /// `below` より下にも、開いているパネルがある。
        more_below: bool,
    },
}

/// 見出しを押した後、ポインタがそこにある間の、上のパネルの高さ。
///
/// たたむと場所が空くので、上のパネルが伸びて、押した見出しが下へ逃げる。続けて押せば開くように、
/// ポインタが離れるまで動かさない。
#[derive(Clone, Debug)]
struct Hold {
    area: egui::Rect,
    header: egui::Rect,
    above: Vec<(Part, f32)>,
}

/// 列の状態。
#[derive(Debug, Default)]
pub struct SideColumn {
    layout: SideLayout,
    /// 中身が全部見える高さ [px]（[`Part::ALL`] の順）。開いている間に、いちばん高かったもの。
    natural: [f32; 3],
    drag: Option<Drag>,
    hold: Option<Hold>,
    /// 押された見出し。中身を描き終えてから効かせる。描く間に、打ちかけの値が確定する。
    pending: Option<(Part, Act)>,
    /// 直近に描いた場所（テスト用）。
    #[cfg(test)]
    drawn: Vec<(Part, egui::Rect, egui::Rect)>,
}

/// パネル 1 枚の場所。
#[derive(Clone, Copy, Debug)]
struct Place {
    part: Part,
    header: egui::Rect,
    /// 中身。たたんでいれば `None`。
    body: Option<egui::Rect>,
}

/// `part` の見出しを押したときの、上で開いているパネルの高さ。
fn hold_above(places: &[Place], part: Part, area: egui::Rect) -> Option<Hold> {
    let at = places.iter().position(|p| p.part == part)?;
    let above = places[..at].iter();
    Some(Hold {
        area,
        header: places[at].header,
        above: above
            .filter_map(|p| Some((p.part, p.body?.bottom() - p.header.bottom())))
            .collect(),
    })
}

impl SideColumn {
    #[must_use]
    pub fn layout(&self) -> SideLayout {
        self.layout
    }

    pub fn set_layout(&mut self, layout: SideLayout) {
        self.layout = layout;
    }

    #[must_use]
    pub fn is_folded(&self, part: Part) -> bool {
        self.layout.part(part).folded
    }

    pub fn set_folded(&mut self, part: Part, folded: bool) {
        self.layout.part_mut(part).folded = folded;
        self.forget_content(part);
    }

    /// 中身の高さを測り直す。
    pub fn forget_content(&mut self, part: Part) {
        self.natural[part as usize] = 0.0;
    }

    /// `part` を、× を押したときと同じに閉じる。
    pub fn close_later(&mut self, part: Part) {
        self.pending = Some((part, Act::Close));
    }

    /// 押された見出し。
    pub fn take_act(&mut self) -> Option<(Part, Act)> {
        self.pending.take()
    }

    /// `open` のパネルを積んだ列を出す。`add_body` が 1 枚ごとの中身を描き、
    /// 中で自分でスクロールして隠した高さを返す。
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        open: &[Part],
        mut add_body: impl FnMut(Part, &mut egui::Ui) -> f32,
    ) {
        #[cfg(test)]
        self.drawn.clear();
        if open.is_empty() {
            self.drag = None;
            return;
        }
        let room = ui.available_width();
        let width = self.layout.width_in(room);
        egui::Panel::right("side_column")
            .exact_size(width)
            .resizable(false)
            .frame(egui::Frame::new().fill(ui.visuals().panel_fill))
            .show(ui, |ui| {
                let area = ui.max_rect();
                let pointer = ui.input(|i| i.pointer.latest_pos());
                let stays = |hold: &Hold| {
                    hold.area == area && pointer.is_some_and(|p| hold.header.contains(p))
                };
                if self.hold.as_ref().is_some_and(|hold| !stays(hold)) {
                    self.hold = None;
                }
                let places = self.places(open, area);
                for place in &places {
                    self.header(ui, *place);
                    if let Some(body) = place.body {
                        self.body(ui, place.part, body, &mut add_body);
                    }
                    #[cfg(test)]
                    self.drawn.push((
                        place.part,
                        place.header,
                        place.body.unwrap_or(egui::Rect::NOTHING),
                    ));
                }
                if let Some((part, Act::Fold)) = self.pending {
                    self.hold = hold_above(&places, part, area);
                }
                // 境目は、重なる中身より後に置いて掴ませる。
                self.edges(ui, &places);
                self.width_edge(ui, area, room);
                ui.advance_cursor_after_rect(area);
            });
    }

    fn places(&self, open: &[Part], area: egui::Rect) -> Vec<Place> {
        let is_shown = |part: &Part| !self.is_folded(*part);
        let held = |part: Part| {
            let above = &self.hold.as_ref()?.above;
            above.iter().find(|(p, _)| *p == part).map(|(_, h)| *h)
        };
        let wants: Vec<Want> = open
            .iter()
            .copied()
            .filter(is_shown)
            .filter(|part| held(*part).is_none())
            .map(|part| Want {
                natural: self.natural[part as usize],
                fixed: self.layout.part(part).height,
            })
            .collect();
        let mut fixed_height = 0.0;
        for part in open {
            fixed_height += HEADER_HEIGHT + if is_shown(part) { GAP } else { 1.0 };
            if is_shown(part) {
                fixed_height += held(*part).unwrap_or(0.0);
            }
        }
        // いちばん下がたたんであれば、残りは列の下に空ける。見出しを下の端まで押しやらない。
        let fill = open.last().is_some_and(is_shown);
        let mut heights = body_heights(&wants, area.height() - fixed_height, fill).into_iter();
        let inside = area.x_range().shrink(MARGIN);
        let mut y = area.top();
        open.iter()
            .map(|&part| {
                let header = egui::Rect::from_x_y_ranges(area.x_range(), y..=y + HEADER_HEIGHT);
                y = header.bottom();
                let height = is_shown(&part)
                    .then(|| held(part).unwrap_or_else(|| heights.next().unwrap_or(0.0)));
                let body = height.map(|h| egui::Rect::from_x_y_ranges(inside, y + 3.0..=y + h));
                y += height.map_or(1.0, |h| h + GAP);
                Place { part, header, body }
            })
            .collect()
    }

    /// 中身。幅も高さも、収まらない分は中でスクロールする。
    fn body(
        &mut self,
        ui: &mut egui::Ui,
        part: Part,
        rect: egui::Rect,
        add_body: &mut impl FnMut(Part, &mut egui::Ui) -> f32,
    ) {
        // ID を並び順から切り離す。上のパネルが開いたり閉じたりしても、入力中の欄が変わらない。
        let id = egui::Id::new(("side_body", part as usize));
        let builder = egui::UiBuilder::new()
            .id(id)
            .max_rect(rect)
            .layout(egui::Layout::top_down(egui::Align::Min));
        let output = ui
            .scope_builder(builder, |ui| {
                egui::ScrollArea::both()
                    .id_salt("scroll")
                    .auto_shrink(false)
                    .min_scrolled_height(0.0)
                    .show(ui, |ui| add_body(part, ui))
            })
            .inner;
        // 見出しとの間の余白を足す。
        let height = (output.content_size.y + output.inner).ceil() + 3.0;
        let natural = &mut self.natural[part as usize];
        // 縮めない。図形を選び直すたびに、下のパネルが上下に動かないように。
        if height > *natural {
            *natural = height;
            ui.ctx().request_repaint();
        }
    }

    fn header(&mut self, ui: &egui::Ui, place: Place) {
        let Place { part, header, body } = place;
        let title = part.title();
        // キーボードのフォーカスは取らない（ADR-0037）。
        let id = egui::Id::new(("side_header", part as usize));
        let close_rect = header.with_min_x(header.right() - CLOSE_WIDTH);
        let fold = ui.interact(header.with_max_x(close_rect.left()), id, egui::Sense::CLICK);
        let close = ui.interact(close_rect, id.with("close"), egui::Sense::CLICK);
        let name = |response: &egui::Response, name: &str| {
            let info = egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name);
            response.widget_info(|| info.clone());
        };
        name(&fold, &format!("{title}パネル"));
        name(&close, &format!("{title}を閉じる"));

        let visuals = ui.visuals();
        let painter = ui.painter();
        painter.rect_filled(header, 0.0, visuals.faint_bg_color);
        for part in [&fold, &close] {
            if part.hovered() {
                painter.rect_filled(part.rect, 0.0, visuals.widgets.hovered.weak_bg_fill);
            }
        }
        let line = visuals.widgets.noninteractive.bg_stroke;
        painter.hline(header.x_range(), header.top(), line);
        painter.hline(header.x_range(), header.bottom(), line);
        // 三角と × は、フォントに無いことがあるので描く。
        let c = egui::pos2(header.left() + 14.0, header.center().y);
        let triangle = if body.is_some() {
            [(-4.5, -2.5), (4.5, -2.5), (0.0, 3.5)]
        } else {
            [(-2.5, -4.5), (3.5, 0.0), (-2.5, 4.5)]
        };
        let points = triangle.map(|(x, y)| c + egui::vec2(x, y)).to_vec();
        painter.add(egui::Shape::convex_polygon(
            points,
            visuals.text_color(),
            egui::Stroke::NONE,
        ));
        painter.text(
            egui::pos2(header.left() + 26.0, header.center().y),
            egui::Align2::LEFT_CENTER,
            title,
            egui::TextStyle::Button.resolve(ui.style()),
            visuals.strong_text_color(),
        );
        let ink = egui::Stroke::new(1.5, visuals.text_color());
        let c = close_rect.center();
        for (x, y) in [(3.5, 3.5), (3.5, -3.5)] {
            let d = egui::vec2(x, y);
            painter.line_segment([c - d, c + d], ink);
        }

        let how = if body.is_some() {
            "押すとたたみます"
        } else {
            "押すと開きます"
        };
        let hand = egui::CursorIcon::PointingHand;
        let act = if fold.on_hover_cursor(hand).on_hover_text(how).clicked() {
            Act::Fold
        } else if close
            .on_hover_cursor(hand)
            .on_hover_text("閉じる")
            .clicked()
        {
            Act::Close
        } else {
            return;
        };
        self.pending = Some((part, act));
        ui.ctx().request_repaint();
    }

    /// 開いているパネルの間の境目。
    fn edges(&mut self, ui: &egui::Ui, places: &[Place]) {
        let shown: Vec<(Part, f32, f32)> = places
            .iter()
            .filter_map(|p| {
                p.body
                    .map(|b| (p.part, b.bottom(), b.bottom() - p.header.bottom()))
            })
            .collect();
        let mut dragging = false;
        for (i, pair) in shown.windows(2).enumerate() {
            let (above, bottom, height) = pair[0];
            let (below, _, below_height) = pair[1];
            let area = places[0].header.x_range();
            let rect = egui::Rect::from_x_y_ranges(area, bottom..=bottom + GAP);
            let response = ui
                .interact(
                    rect,
                    egui::Id::new(("side_edge", above as usize)),
                    egui::Sense::drag().union(egui::Sense::CLICK),
                )
                .on_hover_and_drag_cursor(egui::CursorIcon::ResizeVertical);
            paint_edge(ui, &response, [rect.left_center(), rect.right_center()]);
            if response.double_clicked() {
                for (part, ..) in &shown {
                    self.layout.part_mut(*part).height = None;
                    self.forget_content(*part);
                }
                ui.ctx().request_repaint();
                continue;
            }
            let Some(pointer) = response.interact_pointer_pos() else {
                continue;
            };
            if response.drag_started() {
                // いま見えている高さで決める。動かしていない境目が、つられて動かないように。
                for (part, _, height) in &shown[..shown.len() - 1] {
                    self.layout.part_mut(*part).height = Some(*height);
                }
                self.drag = Some(Drag::Height {
                    above,
                    below,
                    from: pressed_at(ui).unwrap_or(pointer).y,
                    shown: (height, below_height),
                    more_below: i + 2 < shown.len(),
                });
            }
            if let (
                true,
                Some(Drag::Height {
                    above,
                    below,
                    from,
                    shown: (height, below_height),
                    more_below,
                }),
            ) = (response.dragged(), self.drag)
            {
                dragging = true;
                let both = height + below_height;
                let least = MIN_BODY.min(height).min(below_height);
                let wanted = (height + pointer.y - from).clamp(least, both - least);
                self.layout.part_mut(above).height = Some(wanted.round());
                if more_below {
                    self.layout.part_mut(below).height = Some((both - wanted).round());
                }
                ui.ctx().request_repaint();
            }
        }
        if !dragging && matches!(self.drag, Some(Drag::Height { .. })) {
            self.drag = None;
        }
    }

    /// 列の左の境目。`room` … 作図領域と列を合わせた幅 [px]。
    fn width_edge(&mut self, ui: &egui::Ui, area: egui::Rect, room: f32) {
        let rect = area.with_max_x(area.left() + MARGIN - 1.0);
        let response = ui
            .interact(
                rect,
                egui::Id::new("side_width"),
                egui::Sense::drag().union(egui::Sense::CLICK),
            )
            .on_hover_and_drag_cursor(egui::CursorIcon::ResizeHorizontal);
        let x = area.left() + 1.0;
        let line = [egui::pos2(x, area.top()), egui::pos2(x, area.bottom())];
        ui.painter()
            .line_segment(line, ui.visuals().widgets.noninteractive.bg_stroke);
        paint_edge(ui, &response, line);
        if response.double_clicked() {
            self.layout.width = DEFAULT_WIDTH;
            ui.ctx().request_repaint();
            return;
        }
        let pointer = response.interact_pointer_pos();
        if let (true, Some(pointer)) = (response.drag_started(), pointer) {
            self.drag = Some(Drag::Width {
                from: pressed_at(ui).unwrap_or(pointer).x,
                shown: area.width(),
                kept: self.layout.width,
            });
        }
        match (response.dragged(), pointer, self.drag) {
            (true, Some(pointer), Some(Drag::Width { from, shown, kept })) => {
                let wanted = (shown + from - pointer.x).clamp(*WIDTHS.start(), widest(room));
                // 動かして戻しただけなら、狭い画面で細く見せていても、覚えている幅のままにする。
                let is_back = (wanted - shown).abs() < 0.5;
                self.layout.width = if is_back { kept } else { wanted.round() };
                ui.ctx().request_repaint();
            }
            (false, _, Some(Drag::Width { .. })) => self.drag = None,
            _ => {}
        }
    }

    /// 直近に描いた、`part` の見出しと中身の場所（テスト用）。
    #[cfg(test)]
    pub fn drawn(&self, part: Part) -> Option<(egui::Rect, egui::Rect)> {
        let found = self.drawn.iter().find(|(p, ..)| *p == part)?;
        Some((found.1, found.2))
    }
}

/// 主ボタンを押した位置。
fn pressed_at(ui: &egui::Ui) -> Option<egui::Pos2> {
    ui.input(|i| i.pointer.press_origin())
}

/// 掴める・掴んでいる境目を示す線。
fn paint_edge(ui: &egui::Ui, response: &egui::Response, line: [egui::Pos2; 2]) {
    let widgets = &ui.visuals().widgets;
    let stroke = if response.dragged() {
        widgets.active.fg_stroke
    } else if response.hovered() {
        widgets.hovered.fg_stroke
    } else {
        return;
    };
    ui.painter().line_segment(line, stroke);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn auto(natural: f32) -> Want {
        Want {
            natural,
            fixed: None,
        }
    }

    fn fixed(height: f32) -> Want {
        Want {
            natural: 1000.0,
            fixed: Some(height),
        }
    }

    fn assert_heights(wants: &[Want], room: f32, expected: &[f32]) {
        let got = body_heights(wants, room, true);
        let near = got.iter().zip(expected).all(|(a, b)| (a - b).abs() < 0.01);
        assert!(
            near && got.len() == expected.len(),
            "{got:?} / {expected:?}"
        );
    }

    #[test]
    fn there_is_room_so_each_fits_its_content_and_the_last_fills_the_rest() {
        assert_heights(&[auto(100.0), auto(150.0)], 600.0, &[100.0, 500.0]);
        assert_heights(
            &[auto(10.0), auto(10.0)],
            600.0,
            &[MIN_BODY, 600.0 - MIN_BODY],
        );
        assert_heights(&[auto(10.0)], 600.0, &[600.0]);
    }

    #[test]
    fn a_shortage_is_shared_equally_but_small_ones_keep_all_they_need() {
        let huge = auto(2000.0);
        assert_heights(&[huge, huge, huge], 600.0, &[200.0, 200.0, 200.0]);
        assert_heights(&[huge, auto(100.0), huge], 600.0, &[250.0, 100.0, 250.0]);
    }

    /// 決めた高さは、ほかの中身が増えても変わらない。それでも、どのパネルも 3 行は見える。
    #[test]
    fn a_chosen_height_comes_first_but_leaves_three_rows_for_the_others() {
        let huge = auto(2000.0);
        assert_heights(&[fixed(300.0), huge], 600.0, &[300.0, 300.0]);
        assert_heights(&[fixed(900.0), huge], 600.0, &[600.0 - MIN_BODY, MIN_BODY]);
        assert_heights(&[fixed(100.0), auto(80.0)], 600.0, &[100.0, 500.0]);
    }

    /// 3 行ずつも入らない低い画面では、等分する。
    #[test]
    fn a_very_low_window_shares_what_is_left() {
        let huge = auto(2000.0);
        assert_heights(&[huge, fixed(300.0), huge], 90.0, &[30.0, 30.0, 30.0]);
        assert_heights(&[huge, huge], -5.0, &[0.0, 0.0]);
    }

    #[test]
    fn the_column_leaves_room_for_the_canvas() {
        let wide = SideLayout {
            width: 600.0,
            ..SideLayout::default()
        };
        for (room, width) in [(1280.0, 600.0), (800.0, 400.0), (500.0, 240.0)] {
            assert!((wide.width_in(room) - width).abs() < 0.01, "{room}");
        }
    }
}
