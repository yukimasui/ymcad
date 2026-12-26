//! 印刷の設定を、設定ファイルに書く言葉（`settings.rs` の表から使う）。
//!
//! 言葉を変えると、前に書いた設定が読めなくなる。

use cad_core::pdf::{Ink, Paper, Zoom};

use super::{read_ratio, FileKind, PaperChoice, PrintSettings, Range, Target, Turn};

/// 用紙の名前。[`cad_core::pdf::PAPERS`] の順。
const PAPER_NAMES: [&str; 8] = ["a4", "a3", "a2", "a1", "a0", "b5", "b4", "hagaki"];
/// プリンタの名前の前に付ける言葉。
const PRINTER: &str = "printer ";
/// 図に合わせる用紙。
const FITTED: &str = "fitted";

pub fn parse_kind(text: &str) -> Option<FileKind> {
    FileKind::ALL.into_iter().find(|k| k.extension() == text)
}

pub fn format_kind(kind: FileKind) -> String {
    kind.extension().to_owned()
}

pub fn parse_target(text: &str) -> Option<Target> {
    if let Some(kind) = parse_kind(text) {
        return Some(Target::File(kind));
    }
    let name = text.strip_prefix(PRINTER)?.trim();
    (!name.is_empty()).then(|| Target::Printer(name.to_owned()))
}

pub fn format_target(target: &Target) -> String {
    match target {
        Target::File(kind) => format_kind(*kind),
        Target::Printer(name) => format!("{PRINTER}{name}"),
    }
}

/// `a3` か、`fitted` か、`420x297`（mm）。
pub fn parse_paper(text: &str) -> Option<PaperChoice> {
    if text == FITTED {
        return Some(PaperChoice::Fitted);
    }
    if let Some(i) = PAPER_NAMES.iter().position(|name| *name == text) {
        return Some(PaperChoice::Named(i));
    }
    let (width, height) = text.split_once('x')?;
    let side = |text: &str| text.parse().ok().filter(|v| Paper::SIDE.contains(v));
    let paper = Paper::new(side(width)?, side(height)?);
    Some(PaperChoice::Custom(paper))
}

pub fn format_paper(paper: PaperChoice) -> String {
    match paper {
        PaperChoice::Named(i) => PAPER_NAMES[i].to_owned(),
        PaperChoice::Custom(paper) => format!("{}x{}", paper.width, paper.height),
        PaperChoice::Fitted => FITTED.to_owned(),
    }
}

/// 向き・範囲・色の言葉。
const TURNS: [(&str, Turn); 3] = [
    ("auto", Turn::Auto),
    ("portrait", Turn::Portrait),
    ("landscape", Turn::Landscape),
];
const RANGES: [(&str, Range); 2] = [("all", Range::All), ("view", Range::View)];
const INKS: [(&str, Ink); 3] = [
    ("black", Ink::Black),
    ("gray", Ink::Gray),
    ("color", Ink::Color),
];

fn value_of<T: Copy>(table: &[(&str, T)], text: &str) -> Option<T> {
    let found = table.iter().find(|(name, _)| *name == text);
    found.map(|(_, value)| *value)
}

fn name_of<T: PartialEq>(table: &[(&str, T)], value: &T) -> String {
    let found = table.iter().find(|(_, v)| v == value);
    found.unwrap_or(&table[0]).0.to_owned()
}

pub fn parse_turn(text: &str) -> Option<Turn> {
    value_of(&TURNS, text)
}

pub fn format_turn(turn: Turn) -> String {
    name_of(&TURNS, &turn)
}

pub fn parse_range(text: &str) -> Option<Range> {
    value_of(&RANGES, text)
}

/// 図面の上で囲んだ範囲は、ほかの図面では意味が無いので、全体（表の先頭）と書く。
pub fn format_range(range: Range) -> String {
    name_of(&RANGES, &range)
}

pub fn parse_ink(text: &str) -> Option<Ink> {
    value_of(&INKS, text)
}

pub fn format_ink(ink: Ink) -> String {
    name_of(&INKS, &ink)
}

/// `fit` か `1:50`。
pub fn parse_zoom(text: &str) -> Option<Zoom> {
    if text == "fit" {
        return Some(Zoom::Fit);
    }
    text.contains(':')
        .then(|| read_ratio(text))?
        .map(Zoom::Fixed)
}

pub fn format_zoom(zoom: Zoom) -> String {
    match zoom {
        Zoom::Fit => "fit".to_owned(),
        Zoom::Fixed(ratio) => ratio.to_string(),
    }
}

pub fn parse_side(text: &str) -> Option<f64> {
    let side = text.parse().ok();
    side.filter(|v| Paper::SIDE.contains(v))
}

pub fn parse_margin(text: &str) -> Option<f64> {
    let margin = text.parse().ok();
    margin.filter(|v| PrintSettings::MARGINS.contains(v))
}

pub fn parse_line_width(text: &str) -> Option<f64> {
    let width = text.parse().ok();
    width.filter(|v| PrintSettings::LINE_WIDTHS.contains(v))
}

pub fn parse_dpi(text: &str) -> Option<f64> {
    let dpi = text.parse().ok();
    dpi.filter(|v| PrintSettings::RESOLUTIONS.contains(v))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_core::pdf::{Ratio, PAPERS};

    #[test]
    fn every_choice_reads_back() {
        let custom = PaperChoice::Custom(Paper::new(1000.0, 420.5));
        let others = [custom, PaperChoice::Fitted];
        for paper in (0..PAPERS.len()).map(PaperChoice::Named).chain(others) {
            assert_eq!(parse_paper(&format_paper(paper)), Some(paper));
        }
        for (_, turn) in TURNS {
            assert_eq!(parse_turn(&format_turn(turn)), Some(turn));
        }
        for (_, range) in RANGES {
            assert_eq!(parse_range(&format_range(range)), Some(range));
        }
        for (_, ink) in INKS {
            assert_eq!(parse_ink(&format_ink(ink)), Some(ink));
        }
        for zoom in [Zoom::Fit, Zoom::Fixed(Ratio::new(1.0, 75.0))] {
            assert_eq!(parse_zoom(&format_zoom(zoom)), Some(zoom));
        }
        let files = FileKind::ALL.map(Target::File);
        let printer = Target::Printer("Office_A3".to_owned());
        for target in files.into_iter().chain([printer]) {
            assert_eq!(parse_target(&format_target(&target)), Some(target));
        }
        assert_eq!(format_range(Range::Window), "all");
    }

    #[test]
    fn values_that_cannot_be_used_are_ignored() {
        for text in ["a7", "0x297", "420", "NaNx10", "420x297x1", "-420x297"] {
            assert_eq!(parse_paper(text), None, "{text}");
        }
        for text in ["1:0", "50", "", "1:NaN"] {
            assert_eq!(parse_zoom(text), None, "{text}");
        }
        for text in ["9.9", "5081", "NaN", "-160"] {
            assert_eq!(parse_side(text), None, "{text}");
        }
        for text in ["-1", "NaN", "1001", "十"] {
            assert_eq!(parse_margin(text), None, "{text}");
        }
        for text in ["0", "-0.1", "inf", "6"] {
            assert_eq!(parse_line_width(text), None, "{text}");
        }
        for text in ["29", "1201", "NaN", "300dpi"] {
            assert_eq!(parse_dpi(text), None, "{text}");
        }
        for text in ["", "printer ", "lp"] {
            assert_eq!(parse_target(text), None, "{text}");
        }
    }
}
