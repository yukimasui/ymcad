//! 履歴の答え（測った値）の数字を、クリックで写す（Issue #155）。
//!
//! 答えの行には数がいくつも並ぶので、行ごとではなく、指した数だけを写す。文字を選んで `Ctrl+C` で写すのも
//! 今までどおり使える。

use std::ops::Range;
use std::time::Duration;

use egui::text_selection::LabelSelectionState;

use super::history::line_text;
use super::HistoryLine;

/// 写したことを知らせておく時間 [秒]。
const TOLD_SECS: f64 = 2.0;
/// 知らせと行の間 [px]。
const TOLD_GAP: f32 = 16.0;

/// 最後に写した所。
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Copied {
    /// 履歴の何行目か。
    line: usize,
    number: String,
    /// 写した時刻 [秒]。
    at: f64,
}

/// `text` の `index` 文字目にかかる数。`350,250` のような座標は、入力欄へ写せるように 1 つとみなす。
fn number_at(text: &str, index: usize) -> Option<Range<usize>> {
    let chars: Vec<char> = text.chars().collect();
    let is_part = |i: usize| {
        let is_digit = |i: usize| chars.get(i).is_some_and(char::is_ascii_digit);
        match chars.get(i) {
            Some('0'..='9') => true,
            Some('-') => is_digit(i + 1),
            Some('.') => is_digit(i + 1) && i > 0 && is_digit(i - 1),
            Some(',') => {
                i > 0 && is_digit(i - 1) && (is_digit(i + 1) || chars.get(i + 1) == Some(&'-'))
            }
            _ => false,
        }
    };
    if !is_part(index) {
        return None;
    }
    let start = (0..index).rev().find(|i| !is_part(*i)).map_or(0, |i| i + 1);
    let end = (index..=chars.len()).find(|i| !is_part(*i))?;
    // 名前の中の数字（`P2`・`2F`）は、測った値ではない。
    let is_letter = |i: usize| chars.get(i).is_some_and(char::is_ascii_alphabetic);
    let is_in_name = is_letter(end) || start.checked_sub(1).is_some_and(is_letter);
    (!is_in_name).then_some(start..end)
}

/// 答えの 1 行。指した数に下線を引き、クリックで写す。`index` … 履歴の何行目か。
pub(super) fn answer_line(
    ui: &mut egui::Ui,
    (index, line): (usize, &HistoryLine),
    pitch: f32,
    is_selectable: bool,
    copied: &mut Option<Copied>,
) -> egui::Response {
    let color = ui.visuals().text_color();
    let label = egui::Label::new(line_text(ui, line, pitch))
        .selectable(is_selectable)
        .sense(egui::Sense::click());
    let (pos, galley, mut response) = label.layout_in_ui(ui);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Label, ui.is_enabled(), galley.text())
    });
    let pointed = response.hover_pos().and_then(|at| {
        let rows = galley.rows.iter();
        let mut rows = rows.filter(|r| r.rect().translate(pos.to_vec2()).contains(at));
        rows.next()?;
        // 文字の右半分では、次の文字の前になる。
        let near = galley.cursor_from_pos(at - pos).index.0;
        let left = |i: usize| {
            let cursor = egui::text::CCursor::new(i);
            pos.x + galley.pos_from_cursor(cursor).left()
        };
        let under = if near > 0 && at.x < left(near) {
            near - 1
        } else {
            near
        };
        number_at(&line.text, under)
    });
    let lines_of = |range: &Range<usize>| {
        let at = |i: usize| galley.pos_from_cursor(egui::text::CCursor::new(i));
        (at(range.start).left_bottom(), at(range.end).left_bottom())
    };
    let underline = pointed.as_ref().map(lines_of);
    let right = pos.x + galley.size().x;
    if is_selectable {
        let none = egui::Stroke::NONE;
        LabelSelectionState::label_text_selection(ui, &response, pos, galley, color, none);
    } else {
        ui.painter().galley(pos, galley, color);
    }
    // 折り返しにかかった数には引かない。
    if let Some((from, to)) = underline.filter(|(from, to)| from.y == to.y) {
        // 行の下の端に引くと、いちばん下の行では切れて見えない。
        let offset = pos.to_vec2() - egui::vec2(0.0, 1.5);
        let stroke = egui::Stroke::new(1.0, ui.visuals().strong_text_color());
        ui.painter()
            .line_segment([from + offset, to + offset], stroke);
    }
    let now = ui.input(|i| i.time);
    if let Some(range) = pointed {
        let number: String = line
            .text
            .chars()
            .take(range.end)
            .skip(range.start)
            .collect();
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        if response.clicked() {
            ui.ctx().copy_text(number.clone());
            *copied = Some(Copied {
                line: index,
                number: number.clone(),
                at: now,
            });
        }
        response = response.on_hover_text(format!("クリックで {number} をコピーします"));
    }
    if let Some(told) = copied.as_ref().filter(|c| c.line == index) {
        let left = told.at + TOLD_SECS - now;
        if left > 0.0 {
            let text = format!("{} をコピーしました", told.number);
            let font = egui::TextStyle::Monospace.resolve(ui.style());
            let at = egui::pos2(right + TOLD_GAP, response.rect.center().y);
            let color = ui.visuals().strong_text_color();
            ui.painter()
                .text(at, egui::Align2::LEFT_CENTER, text, font, color);
            ui.ctx()
                .request_repaint_after(Duration::from_secs_f64(left));
        } else {
            *copied = None;
        }
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pointed_number_is_found() {
        let at = |text: &str, part: &str| {
            let byte = text.find(part).expect("ある");
            let index = text[..byte].chars().count();
            number_at(text, index)
                .map(|r| text.chars().take(r.end).skip(r.start).collect::<String>())
        };
        let measured = "長さ 360.5551 横 300 縦 200 角度 33.69° 合計 -721.1";
        assert_eq!(at(measured, "60.5").as_deref(), Some("360.5551"));
        assert_eq!(at(measured, ".5551").as_deref(), Some("360.5551"));
        assert_eq!(at(measured, "33").as_deref(), Some("33.69"));
        assert_eq!(at(measured, "721").as_deref(), Some("-721.1"));
        assert_eq!(at(measured, "横"), None);
        assert_eq!(at(measured, " 横"), None);
        assert_eq!(at("座標 -350,250.5", "250").as_deref(), Some("-350,250.5"));
        assert_eq!(at("座標 350,-250", "350").as_deref(), Some("350,-250"));
        assert_eq!(
            at("面積 10500000（10.50 ㎡）", "10.5").as_deref(),
            Some("10.50")
        );
        assert_eq!(at("種類 2F-A P12", "2F"), None);
        assert_eq!(at("種類 2F-A P12", "12"), None);
        assert_eq!(number_at("300", 3), None);
    }
}
