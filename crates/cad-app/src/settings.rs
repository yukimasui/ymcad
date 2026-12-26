//! 次の起動まで覚える設定（Issue #118、ADR-0057）。`名前 = 値` を 1 行に 1 つ、`#` は注釈。
//!
//! **設定のせいで起動できない・図面が開けないことがないようにする。** 読めない所はその項目だけ
//! 既定値にする。知らない項目と注釈は書き戻すときに残す（新しい版の設定を古い版が消さない）。
//!
//! 項目を足すときは、[`Settings`] のフィールドと [`ITEMS`] の 1 行を足し、アプリ側の
//! `current_settings` / `apply_settings`（`app.rs`）につなぐ。

use std::path::PathBuf;

use cad_core::geom::construct::POLYGON_SIDES;
use cad_core::geom::offset::MAX_DISTANCE;
use cad_core::geom::OffsetCorner;
use cad_core::snap::{SnapKind, SnapModes};

use crate::cmdline::history;
use crate::print::{remember, PrintSettings, Target};
use crate::properties_edit::display_deg;
use crate::side_column::{SideLayout, HEIGHTS, WIDTHS};
use crate::storage;
use crate::tools::array::FULL_TURN;
use crate::tools::text::{align_name, align_of};
use crate::tools::ToolSettings;
use cad_core::geom::tolerance::wrap_signed;

/// 変わってから書くまでに、落ち着くのを待つ秒数。
pub const SETTLE_SECONDS: f64 = 1.0;

/// ウィンドウの大きさの下限（`main.rs` の最小の大きさと同じ）と上限 [px]。
pub const MIN_WINDOW: [f32; 2] = [640.0, 480.0];
const MAX_WINDOW: f32 = 16384.0;

/// 覚える設定の値。
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub osnap: bool,
    /// 吸い付くスナップの種類。
    pub osnap_modes: SnapModes,
    pub ortho: bool,
    pub polar: bool,
    pub grid: bool,
    pub grid_snap: bool,
    pub dynamic_input: bool,
    pub hint: bool,
    pub layer_panel: bool,
    pub properties_panel: bool,
    pub component_panel: bool,
    /// 右に積むパネルの幅・高さ・たたんでいるか。
    pub side: SideLayout,
    /// 画面下の履歴の行数。
    pub history_rows: u16,
    /// 最大化していないときのウィンドウの幅と高さ [px]。
    pub window_width: f32,
    pub window_height: f32,
    pub maximized: bool,
    /// FILLET の半径・CHAMFER の距離・RECTANGLE の角丸の半径・OFFSET の距離と角・TEXT の高さなど。
    pub tools: ToolSettings,
    /// 自動保存（Issue #124）をするか。画面からは切り替えられない。
    pub autosave: bool,
    /// 変更が続いている間、自動保存する間隔 [秒]。
    pub autosave_interval: f64,
    /// 印刷（`Ctrl+P`）の設定。
    pub print: PrintSettings,
    /// 書き出し（`EXPORT`）の設定。
    pub export: PrintSettings,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            osnap: true,
            osnap_modes: SnapModes::default(),
            ortho: false,
            polar: false,
            grid: true,
            grid_snap: false,
            dynamic_input: true,
            hint: true,
            layer_panel: false,
            properties_panel: false,
            component_panel: false,
            side: SideLayout::default(),
            history_rows: history::DEFAULT_ROWS,
            window_width: 1280.0,
            window_height: 800.0,
            maximized: false,
            tools: ToolSettings::default(),
            autosave: true,
            autosave_interval: 60.0,
            print: PrintSettings::default(),
            export: PrintSettings::for_export(),
        }
    }
}

/// 設定の 1 項目。
struct Item {
    name: &'static str,
    /// 値を読む。使えない値なら `false`（設定は変えない）。
    read: fn(&mut Settings, &str) -> bool,
    write: fn(&Settings) -> String,
}

macro_rules! item {
    ($name:expr, $($field:ident).+, $parse:expr, $format:expr) => {
        Item {
            name: $name,
            read: |s, text| match $parse(text) {
                Some(value) => {
                    s.$($field).+ = value;
                    true
                }
                None => false,
            },
            write: |s| $format(s.$($field).+),
        }
    };
}

macro_rules! switch {
    ($name:literal, $field:ident) => {
        item!($name, $field, parse_switch, format_switch)
    };
}

/// 名前・読む・書くの表。書き出すときはこの順。
const ITEMS: &[Item] = &[
    switch!("osnap", osnap),
    item!(
        "osnap_modes",
        osnap_modes,
        parse_snap_modes,
        format_snap_modes
    ),
    switch!("ortho", ortho),
    switch!("polar", polar),
    switch!("grid", grid),
    switch!("grid_snap", grid_snap),
    switch!("dynamic_input", dynamic_input),
    switch!("hint", hint),
    switch!("layer_panel", layer_panel),
    switch!("properties_panel", properties_panel),
    switch!("component_panel", component_panel),
    item!("panel_width", side.width, parse_panel_width, |v: f32| v
        .to_string()),
    item!(
        "layer_panel_folded",
        side.layers.folded,
        parse_switch,
        format_switch
    ),
    item!(
        "layer_panel_height",
        side.layers.height,
        parse_panel_height,
        format_panel_height
    ),
    item!(
        "component_panel_folded",
        side.components.folded,
        parse_switch,
        format_switch
    ),
    item!(
        "component_panel_height",
        side.components.height,
        parse_panel_height,
        format_panel_height
    ),
    item!(
        "properties_panel_folded",
        side.properties.folded,
        parse_switch,
        format_switch
    ),
    item!(
        "properties_panel_height",
        side.properties.height,
        parse_panel_height,
        format_panel_height
    ),
    item!("history_rows", history_rows, parse_rows, |v: u16| v
        .to_string()),
    switch!("autosave", autosave),
    item!(
        "dimensions_follow",
        tools.dimensions_follow,
        parse_switch,
        format_switch
    ),
    item!(
        "autosave_interval",
        autosave_interval,
        parse_interval,
        |v: f64| v.to_string()
    ),
    item!(
        "window_width",
        window_width,
        |t| parse_size(t, MIN_WINDOW[0]),
        |v: f32| v.to_string()
    ),
    item!(
        "window_height",
        window_height,
        |t| parse_size(t, MIN_WINDOW[1]),
        |v: f32| v.to_string()
    ),
    switch!("window_maximized", maximized),
    item!(
        "fillet_radius",
        tools.fillet_radius,
        parse_length_or_zero,
        |v: f64| v.to_string()
    ),
    item!(
        "chamfer_distance1",
        tools.chamfer_d1,
        parse_length_or_zero,
        |v: f64| v.to_string()
    ),
    item!(
        "chamfer_distance2",
        tools.chamfer_d2,
        parse_length_or_zero,
        |v: f64| v.to_string()
    ),
    item!(
        "rectangle_radius",
        tools.rectangle_radius,
        parse_length_or_zero,
        |v: f64| v.to_string()
    ),
    item!(
        "polygon_sides",
        tools.polygon_sides,
        parse_sides,
        |v: u32| v.to_string()
    ),
    item!(
        "polygon_circumscribed",
        tools.polygon_circumscribed,
        parse_switch,
        format_switch
    ),
    item!(
        "offset_distance",
        tools.offset_distance,
        parse_offset_distance,
        |v: f64| v.to_string()
    ),
    item!(
        "offset_corner",
        tools.offset_corner,
        parse_corner,
        format_corner
    ),
    item!(
        "array_polar",
        tools.array.polar,
        parse_switch,
        format_switch
    ),
    item!(
        "array_spacing_x",
        tools.array.spacing_x,
        parse_distance,
        |v: f64| v.to_string()
    ),
    item!(
        "array_spacing_y",
        tools.array.spacing_y,
        parse_distance,
        |v: f64| v.to_string()
    ),
    item!(
        "array_columns",
        tools.array.columns,
        parse_count,
        format_count
    ),
    item!("array_rows", tools.array.rows, parse_count, format_count),
    item!(
        "array_around",
        tools.array.around,
        parse_count,
        format_count
    ),
    item!(
        "array_sweep",
        tools.array.sweep_deg,
        |t| parse_distance(t).filter(|v| *v != 0.0 && v.abs() <= FULL_TURN),
        |v: f64| v.to_string()
    ),
    item!(
        "array_turns",
        tools.array.turns,
        parse_switch,
        format_switch
    ),
    item!(
        "copy_in_a_row",
        tools.array.in_a_row,
        parse_count,
        format_count
    ),
    item!(
        "join_gap",
        tools.join_gap,
        parse_length_or_zero,
        |v: f64| v.to_string()
    ),
    item!(
        "lengthen_by",
        tools.lengthen_by,
        |t: &str| t.parse().ok().filter(|v: &f64| v.is_finite() && *v != 0.0),
        |v: f64| v.to_string()
    ),
    item!(
        "lengthen_total",
        tools.lengthen_total,
        parse_length,
        |v: f64| v.to_string()
    ),
    // 図面に合わせて決める（まだ決めていない）高さは `auto`、折り返さないのは 0。
    item!(
        "text_height",
        tools.text.height,
        |t| match t {
            "auto" => Some(None),
            _ => parse_length(t).map(Some),
        },
        |v: Option<f64>| v.map_or("auto".to_owned(), |v| v.to_string())
    ),
    item!("text_angle", tools.text.rotation, parse_angle, |v: f64| {
        display_deg(v).to_string()
    }),
    item!("text_align", tools.text.align, align_of, |v| align_name(v)
        .0
        .to_owned()),
    Item {
        name: "print_to",
        read: |s, text| {
            let target = remember::parse_target(text);
            target.map(|target| s.print.target = target).is_some()
        },
        write: |s| remember::format_target(&s.print.target),
    },
    Item {
        name: "export_to",
        read: |s, text| {
            let kind = remember::parse_kind(text);
            let target = kind.map(Target::File);
            target.map(|target| s.export.target = target).is_some()
        },
        write: |s| remember::format_target(&s.export.target),
    },
];

/// 印刷と書き出しの、出力先のほかの項目。名前の頭だけが違う。
macro_rules! sheet_items {
    ($name:ident, $head:literal, $of:ident) => {
        const $name: &[Item] = &[
            item!(
                concat!($head, "_paper"),
                $of.paper,
                remember::parse_paper,
                remember::format_paper
            ),
            item!(
                concat!($head, "_long_side"),
                $of.long_side,
                remember::parse_side,
                |v: f64| v.to_string()
            ),
            item!(
                concat!($head, "_turn"),
                $of.turn,
                remember::parse_turn,
                remember::format_turn
            ),
            item!(
                concat!($head, "_range"),
                $of.range,
                remember::parse_range,
                remember::format_range
            ),
            item!(
                concat!($head, "_scale"),
                $of.zoom,
                remember::parse_zoom,
                remember::format_zoom
            ),
            item!(
                concat!($head, "_margin"),
                $of.margin,
                remember::parse_margin,
                |v: f64| v.to_string()
            ),
            item!(
                concat!($head, "_centered"),
                $of.centered,
                parse_switch,
                format_switch
            ),
            item!(
                concat!($head, "_line_width"),
                $of.line_width,
                remember::parse_line_width,
                |v: f64| v.to_string()
            ),
            item!(
                concat!($head, "_color"),
                $of.ink,
                remember::parse_ink,
                remember::format_ink
            ),
            item!(
                concat!($head, "_dpi"),
                $of.dpi,
                remember::parse_dpi,
                |v: f64| v.to_string()
            ),
            item!(
                concat!($head, "_clear"),
                $of.clear,
                parse_switch,
                format_switch
            ),
        ];
    };
}
sheet_items!(PRINT_ITEMS, "print", print);
sheet_items!(EXPORT_ITEMS, "export", export);

/// 全部の項目。書き出す順。
fn all_items() -> impl Iterator<Item = &'static Item> {
    ITEMS.iter().chain(PRINT_ITEMS).chain(EXPORT_ITEMS)
}

/// 画面で断る大きさの値は使わない。
fn parse_offset_distance(text: &str) -> Option<f64> {
    parse_length_or_zero(text).filter(|v| *v <= MAX_DISTANCE)
}

fn parse_sides(text: &str) -> Option<u32> {
    text.parse().ok().filter(|v| POLYGON_SIDES.contains(v))
}

fn parse_corner(text: &str) -> Option<OffsetCorner> {
    match text {
        "sharp" => Some(OffsetCorner::Sharp),
        "round" => Some(OffsetCorner::Round),
        _ => None,
    }
}

fn format_corner(corner: OffsetCorner) -> String {
    match corner {
        OffsetCorner::Sharp => "sharp",
        OffsetCorner::Round => "round",
    }
    .to_owned()
}

fn parse_switch(text: &str) -> Option<bool> {
    match text {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    }
}

fn format_switch(on: bool) -> String {
    if on { "on" } else { "off" }.to_owned()
}

/// ファイルに書く、スナップの種類の名前。変えると、前に書いた設定が読めなくなる。
fn snap_kind_name(kind: SnapKind) -> &'static str {
    match kind {
        SnapKind::Endpoint => "endpoint",
        SnapKind::Midpoint => "midpoint",
        SnapKind::Center => "center",
        SnapKind::Centroid => "centroid",
        SnapKind::Quadrant => "quadrant",
        SnapKind::Intersection => "intersection",
        SnapKind::Insertion => "insertion",
        SnapKind::Perpendicular => "perpendicular",
        SnapKind::Tangent => "tangent",
        SnapKind::Nearest => "nearest",
    }
}

/// 1 つも選んでいないとき。空にすると、値を消してしまった行と見分けられない。
const NO_SNAP_KINDS: &str = "none";

/// 空白で区切った種類の名前。知らない名前が 1 つでもあれば使わない。
fn parse_snap_modes(text: &str) -> Option<SnapModes> {
    if text == NO_SNAP_KINDS {
        return Some(SnapModes::none());
    }
    let kind = |name| {
        SnapKind::all()
            .into_iter()
            .find(|k| snap_kind_name(*k) == name)
    };
    let modes: SnapModes = text.split_whitespace().map(kind).collect::<Option<_>>()?;
    (modes != SnapModes::none()).then_some(modes)
}

fn format_snap_modes(modes: SnapModes) -> String {
    if modes == SnapModes::none() {
        return NO_SNAP_KINDS.to_owned();
    }
    modes
        .enabled()
        .map(snap_kind_name)
        .collect::<Vec<_>>()
        .join(" ")
}

fn parse_size(text: &str, min: f32) -> Option<f32> {
    text.parse().ok().filter(|v| (min..=MAX_WINDOW).contains(v))
}

fn parse_rows(text: &str) -> Option<u16> {
    text.parse().ok().filter(|v| history::ROWS.contains(v))
}

fn parse_panel_width(text: &str) -> Option<f32> {
    text.parse().ok().filter(|v| WIDTHS.contains(v))
}

/// 中身に合わせる（決めていない）高さは `auto`。
fn parse_panel_height(text: &str) -> Option<Option<f32>> {
    if text == "auto" {
        return Some(None);
    }
    text.parse().ok().filter(|v| HEIGHTS.contains(v)).map(Some)
}

fn format_panel_height(height: Option<f32>) -> String {
    height.map_or("auto".to_owned(), |v| v.to_string())
}

/// 0 より大きい値だけ。
fn parse_length(text: &str) -> Option<f64> {
    parse_length_or_zero(text).filter(|v| *v > 0.0)
}

/// 0 以上の値。RECTANGLE の角丸は 0 も使える。FILLET と CHAMFER の 0 は「角をつなぐ」。OFFSET の距離の 0 は「まだ決めていない」。
fn parse_length_or_zero(text: &str) -> Option<f64> {
    text.parse()
        .ok()
        .filter(|v: &f64| v.is_finite() && *v >= 0.0)
}

/// 向きのある長さ。
fn parse_distance(text: &str) -> Option<f64> {
    text.parse().ok().filter(|v: &f64| v.is_finite())
}

/// 個数。0 は「まだ決めていない」。
fn parse_count(text: &str) -> Option<u32> {
    text.parse().ok()
}

fn format_count(count: u32) -> String {
    count.to_string()
}

/// 度で読み、ラジアンにする。
fn parse_angle(text: &str) -> Option<f64> {
    text.parse()
        .ok()
        .filter(|v: &f64| v.is_finite())
        .map(|v| wrap_signed(v.to_radians()))
}

/// 自動保存の間隔。短すぎると書き続け、長すぎると失う作業が増える。
fn parse_interval(text: &str) -> Option<f64> {
    text.parse()
        .ok()
        .filter(|v: &f64| (5.0..=3600.0).contains(v))
}

/// `名前 = 値` の行を分ける。注釈・空行は `None`。
fn split(line: &str) -> Option<(&str, &str)> {
    let line = line.trim();
    if line.starts_with('#') {
        return None;
    }
    line.split_once('=').map(|(k, v)| (k.trim(), v.trim()))
}

/// 内容を読む。返すのは値と、使えなかった行の番号（1 始まり）。
fn parse(text: &str) -> (Settings, Vec<usize>) {
    let mut settings = Settings::default();
    let mut bad = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let ok = match split(line) {
            Some((name, value)) => all_items()
                .find(|item| item.name == name)
                .is_some_and(|item| (item.read)(&mut settings, value)),
            None => line.trim().is_empty() || line.trim().starts_with('#'),
        };
        if !ok {
            bad.push(i + 1);
        }
    }
    // 片方だけ 0 の面取りは無い（画面でも決められない）。手で書いたものは、既定に戻す。
    let tools = &mut settings.tools;
    if (tools.chamfer_d1 > 0.0) != (tools.chamfer_d2 > 0.0) {
        let usual = ToolSettings::default();
        (tools.chamfer_d1, tools.chamfer_d2) = (usual.chamfer_d1, usual.chamfer_d2);
    }
    (settings, bad)
}

/// 元の行を残したまま、知っている項目の値を `settings` に置き換える。無い項目は後ろに足す。
fn render(lines: &[String], settings: &Settings) -> String {
    let mut out = String::new();
    if lines.is_empty() {
        out.push_str("# ymcad の設定。ymcad が終わるときと、設定を変えたときに書き換える。\n");
    }
    let items: Vec<&Item> = all_items().collect();
    let mut written = vec![false; items.len()];
    for line in lines {
        let known =
            split(line).and_then(|(name, _)| items.iter().position(|item| item.name == name));
        match known {
            Some(i) => {
                written[i] = true;
                out.push_str(&format!(
                    "{} = {}\n",
                    items[i].name,
                    (items[i].write)(settings)
                ));
            }
            None => {
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    for (item, _) in items.iter().zip(written).filter(|(_, done)| !done) {
        out.push_str(&format!("{} = {}\n", item.name, (item.write)(settings)));
    }
    out
}

/// 設定ファイル。変わったときだけ書く。
#[derive(Debug, Default)]
pub struct SettingsStore {
    /// 置き場所。`None` は読み書きしない。
    path: Option<PathBuf>,
    /// 読んだ行（注釈と知らない項目を書き戻すため）。
    lines: Vec<String>,
    /// ファイルと同じ（書かなくてよい）値。
    saved: Settings,
    /// 変わった値と、その値になった時刻 [秒]。
    pending: Option<(Settings, f64)>,
    /// 書けなかった値。同じ値は繰り返し書かない（終了時にはもう一度試す）。
    failed: Option<Settings>,
    /// 書けなかったことを案内したか。
    warned: bool,
}

impl SettingsStore {
    /// 読む。返すのは置き場所つきの入れ物・値・起動時に履歴へ出す案内。
    #[must_use]
    pub fn load(path: Option<PathBuf>) -> (Self, Settings, Option<String>) {
        let mut store = Self::default();
        let Some(path) = path else {
            return (store, Settings::default(), None);
        };
        let bytes = match storage::read_or_empty(&path) {
            Ok(bytes) => bytes,
            Err(e) => {
                // 読めないファイルは上書きしない（置き場所なしのままにする）。
                let note = format!(
                    "設定ファイルを読めないので、既定の設定で始めます（今回は保存しません）: {}: {e}",
                    path.display()
                );
                return (store, Settings::default(), Some(note));
            }
        };
        let text = String::from_utf8_lossy(&bytes);
        let (settings, bad) = parse(&text);
        let note = (!bad.is_empty()).then(|| {
            let numbers: Vec<_> = bad.iter().take(5).map(ToString::to_string).collect();
            let more = if bad.len() > 5 { " ほか" } else { "" };
            format!(
                "設定ファイルの {} 行目{more}を読めませんでした（その項目は既定値にします）: {}",
                numbers.join("・"),
                path.display()
            )
        });
        store.lines = text.lines().map(str::to_owned).collect();
        store.saved = settings.clone();
        store.path = Some(path);
        (store, settings, note)
    }

    /// 置き場所があるか（テスト用）。
    #[cfg(test)]
    #[must_use]
    pub fn has_place(&self) -> bool {
        self.path.is_some()
    }

    /// 毎フレーム呼ぶ。変わってから [`SETTLE_SECONDS`] 落ち着いたら書く。
    ///
    /// `now` は秒で数える時計。返すのは、書けなかったときの案内と、次に呼んでほしい秒数。
    pub fn tick(&mut self, current: Settings, now: f64) -> (Option<String>, Option<f64>) {
        if self.path.is_none() || current == self.saved || Some(&current) == self.failed.as_ref() {
            self.pending = None;
            return (None, None);
        }
        let since = match &self.pending {
            Some((value, since)) if *value == current => *since,
            _ => {
                self.pending = Some((current.clone(), now));
                now
            }
        };
        let wait = since + SETTLE_SECONDS - now;
        if wait > 0.0 {
            (None, Some(wait))
        } else {
            (self.flush(current), None)
        }
    }

    /// 変わっていればすぐ書く（終了するとき）。返すのは書けなかったときの案内（1 回だけ）。
    pub fn flush(&mut self, current: Settings) -> Option<String> {
        let path = self.path.as_deref()?;
        if current == self.saved {
            return None;
        }
        let text = render(&self.lines, &current);
        self.pending = None;
        match storage::write_atomic(path, text.as_bytes()) {
            Ok(()) => {
                self.saved = current;
                self.failed = None;
                self.lines = text.lines().map(str::to_owned).collect();
                None
            }
            Err(e) => {
                self.failed = Some(current);
                let first = !std::mem::replace(&mut self.warned, true);
                first.then(|| format!("設定を保存できません: {}: {e}", path.display()))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::print::{FileKind, PaperChoice, Range, Turn};
    use crate::side_column::PartLayout;
    use crate::test_util::TempDir;
    use crate::tools::array::ArraySettings;
    use crate::tools::text::TextSettings;
    use cad_core::pdf::{Ink, Ratio, Zoom};
    use cad_core::text::{HAlign, TextAlign, VAlign};

    fn changed() -> Settings {
        Settings {
            osnap: false,
            osnap_modes: [SnapKind::Center, SnapKind::Nearest].into_iter().collect(),
            ortho: true,
            polar: true,
            grid: false,
            grid_snap: true,
            dynamic_input: false,
            hint: false,
            layer_panel: true,
            properties_panel: true,
            component_panel: true,
            side: SideLayout {
                width: 412.0,
                layers: PartLayout {
                    folded: true,
                    height: Some(140.0),
                },
                components: PartLayout {
                    folded: false,
                    height: Some(99.0),
                },
                properties: PartLayout {
                    folded: true,
                    height: None,
                },
            },
            history_rows: 7,
            window_width: 1024.0,
            window_height: 700.5,
            maximized: true,
            tools: ToolSettings {
                fillet_radius: 0.5,
                chamfer_d1: 2.5,
                chamfer_d2: 1234.0,
                rectangle_radius: 7.25,
                polygon_sides: 12,
                polygon_circumscribed: true,
                dimensions_follow: false,
                offset_distance: 120.5,
                offset_corner: OffsetCorner::Round,
                array: ArraySettings {
                    polar: true,
                    spacing_x: -900.5,
                    spacing_y: 450.0,
                    columns: 5,
                    rows: 3,
                    around: 12,
                    sweep_deg: -90.0,
                    turns: false,
                    in_a_row: 7,
                },
                join_gap: 0.02,
                lengthen_by: -12.5,
                lengthen_total: 910.0,
                text: TextSettings {
                    height: Some(2.5),
                    rotation: std::f64::consts::FRAC_PI_2,
                    align: TextAlign::new(HAlign::Center, VAlign::Middle),
                    // 覚えない（大きさの違う図面では合わない）。
                    wrap_width: None,
                },
            },
            autosave: false,
            autosave_interval: 90.5,
            print: PrintSettings {
                target: Target::Printer("Office_A3".to_owned()),
                paper: PaperChoice::Named(0),
                long_side: 170.0,
                turn: Turn::Portrait,
                range: Range::View,
                zoom: Zoom::Fixed(Ratio::new(1.0, 50.0)),
                margin: 5.5,
                centered: false,
                line_width: 0.25,
                ink: Ink::Gray,
                dpi: 150.0,
                clear: true,
            },
            export: PrintSettings {
                target: Target::File(FileKind::Svg),
                paper: PaperChoice::Named(2),
                long_side: 80.5,
                turn: Turn::Landscape,
                range: Range::View,
                zoom: Zoom::Fixed(Ratio::new(1.0, 20.0)),
                margin: 3.5,
                centered: false,
                line_width: 0.35,
                ink: Ink::Color,
                dpi: 600.0,
                clear: true,
            },
        }
    }

    #[test]
    fn every_item_round_trips() {
        let (back, bad) = parse(&render(&[], &changed()));
        assert!(bad.is_empty(), "{bad:?}");
        assert_eq!(back, changed());
    }

    #[test]
    fn broken_lines_fall_back_item_by_item() {
        let text = "ortho = on\nosnap = maybe\nこわれた行\nwindow_width = 1\n\
                    fillet_radius = NaN\nchamfer_distance1 = -1\n# 注釈\n\npolar=on\nchamfer_distance2 = -0.1\n\
                    rectangle_radius = -0.5\noffset_distance = -1\noffset_corner = 丸\npolygon_sides = 2\n";
        let (s, bad) = parse(text);
        assert_eq!(bad, [2, 3, 4, 5, 6, 10, 11, 12, 13, 14]);
        assert_eq!(
            s,
            Settings {
                ortho: true,
                polar: true,
                ..Settings::default()
            }
        );
    }

    /// 半径・距離の 0（角をつなぐ）は覚える。面取りの片方だけの 0 は使えないので、既定に戻す。
    #[test]
    fn zero_corner_values_are_kept_unless_only_one_distance_is_zero() {
        let corners = |text: &str| {
            let (s, bad) = parse(text);
            assert!(bad.is_empty(), "{bad:?}");
            [
                s.tools.fillet_radius,
                s.tools.chamfer_d1,
                s.tools.chamfer_d2,
            ]
        };
        let zeros = "fillet_radius = 0\nchamfer_distance1 = 0\nchamfer_distance2 = 0\n";
        assert_eq!(corners(zeros), [0.0; 3]);
        assert_eq!(corners("chamfer_distance2 = 0\n"), [10.0; 3]);
    }

    /// スナップの種類は名前で書く。空・知らない名前・書きかけは使わず、1 つも選んでいないのとは区別する。
    #[test]
    fn snap_kinds_are_written_by_name() {
        let all = SnapKind::all().map(SnapModes::only);
        let some = [SnapModes::none(), SnapModes::default(), SnapModes::all()];
        for modes in all.into_iter().chain(some) {
            assert_eq!(parse_snap_modes(&format_snap_modes(modes)), Some(modes));
        }
        let corner = [SnapKind::Endpoint, SnapKind::Intersection];
        assert_eq!(
            parse_snap_modes("endpoint  intersection"),
            Some(corner.into_iter().collect())
        );
        for text in ["", "endpoint corner", "端点", "none endpoint"] {
            assert_eq!(parse_snap_modes(text), None, "{text}");
        }
    }

    /// 自動保存の間隔は、書き続ける値も、いつまでも書かない値も受けない。
    #[test]
    fn autosave_interval_stays_in_range() {
        for (text, used) in [("5", 5.0), ("3600", 3600.0), ("90.5", 90.5)] {
            assert_eq!(parse_interval(text), Some(used));
        }
        for text in ["4.9", "3601", "0", "-60", "NaN", "inf", "1 分", ""] {
            assert_eq!(parse_interval(text), None, "{text}");
        }
    }

    /// 右の列は、読めない幅や高さにしない。
    #[test]
    fn a_column_too_narrow_to_use_is_ignored() {
        assert_eq!(parse_panel_width("300"), Some(300.0));
        for bad in ["0", "-300", "1e9", "NaN", "inf", "広い"] {
            assert_eq!(parse_panel_width(bad), None, "{bad}");
            assert_eq!(parse_panel_height(bad), None, "{bad}");
        }
        assert_eq!(parse_panel_height("auto"), Some(None));
    }

    /// 履歴は、見えなくなる行数にも、画面を埋める行数にもしない。
    #[test]
    fn history_rows_stay_in_range() {
        for (text, used) in [("1", 1), ("3", 3), ("30", 30)] {
            assert_eq!(parse_rows(text), Some(used));
        }
        for text in ["0", "31", "-1", "2.5", "三", ""] {
            assert_eq!(parse_rows(text), None, "{text}");
        }
    }

    /// 知らない項目と注釈は残し、知っている項目だけ置き換える。
    #[test]
    fn unknown_items_and_comments_are_kept() {
        let lines: Vec<String> = ["# 自分のメモ", "theme = solarized", "ortho = off"]
            .map(str::to_owned)
            .into();
        let text = render(&lines, &changed());
        assert!(text.starts_with("# 自分のメモ\ntheme = solarized\northo = on\n"));
        assert_eq!(text.matches("ortho = ").count(), 1);
    }

    #[test]
    fn writes_only_after_a_change_has_settled() {
        let dir = TempDir::new("settings");
        let path = dir.join("cfg/settings.conf");
        let (mut store, settings, note) = SettingsStore::load(Some(path.clone()));
        assert_eq!((&settings, note), (&Settings::default(), None));
        assert_eq!(store.tick(settings.clone(), 0.0), (None, None));
        assert_eq!(store.flush(settings), None);
        assert!(!path.exists(), "変わらなければ書かない");

        assert_eq!(store.tick(changed(), 10.0), (None, Some(1.0)));
        assert_eq!(store.tick(changed(), 10.5), (None, Some(0.5)));
        assert!(!path.exists());
        assert_eq!(store.tick(changed(), 11.0), (None, None));
        assert_eq!(SettingsStore::load(Some(path.clone())).1, changed());

        std::fs::remove_file(&path).expect("消せる");
        assert_eq!(store.flush(changed()), None);
        assert!(!path.exists(), "同じ値は書き直さない");
    }

    #[test]
    fn an_unreadable_file_is_left_alone() {
        let dir = TempDir::new("settings_dir");
        // ディレクトリは読めない（「無い」ではない）。
        let (mut store, settings, note) = SettingsStore::load(Some(dir.path().to_path_buf()));
        assert_eq!(settings, Settings::default());
        assert!(note.is_some());
        assert_eq!(store.flush(changed()), None);
        assert!(dir.path().is_dir());
    }

    #[test]
    fn a_write_failure_is_told_once_and_retried_at_exit() {
        let dir = TempDir::new("settings_ro");
        std::fs::write(dir.join("file"), "").expect("書ける");
        let path = dir.join("file/settings.conf");
        // 親がファイルなので読むと「無い」以外の失敗になりうる。置き場所は直接与える。
        let mut store = SettingsStore {
            path: Some(path.clone()),
            ..SettingsStore::default()
        };
        assert!(store.tick(changed(), 0.0).0.is_none());
        assert!(store.tick(changed(), 2.0).0.is_some(), "1 回目は知らせる");
        assert_eq!(store.tick(changed(), 9.0), (None, None), "繰り返さない");
        assert_eq!(store.flush(changed()), None, "2 回目は黙る");
        // 書けるようになったら、終了時に同じ値でも書く。
        std::fs::remove_file(dir.join("file")).expect("消せる");
        assert_eq!(store.flush(changed()), None);
        assert_eq!(SettingsStore::load(Some(path)).1, changed());
    }

    /// 画面で断る大きさの OFFSET の距離は、書いてあっても使わない。
    #[test]
    fn an_offset_distance_too_large_for_a_drawing_is_ignored() {
        assert_eq!(parse_offset_distance("120.5"), Some(120.5));
        assert_eq!(parse_offset_distance("1e200"), None);
    }
}
