//! ymcad — AutoCAD ライクな 2D CAD。
//!
//! 起動方法は README を参照。Wayland で不調な場合は `WAYLAND_DISPLAY= cargo run` で
//! X11 (XWayland) にフォールバックできる（`WINIT_UNIX_BACKEND` は winit 0.30 で廃止済み）。

// 図面座標は f64。f32 への縮小は viewport.rs の変換関数だけに閉じ込める。
#![forbid(unsafe_code)]

mod app;
mod autosave;
mod baseline;
mod cli;
mod clipboard;
mod clock;
mod cmdline;
mod command_label;
mod component_panel;
mod confirm;
mod context_menu;
mod drafting;
mod editing;
mod enclosed;
mod file_dialog;
mod file_ops;
mod grid;
mod grips;
mod hatch_bar;
mod hatch_patterns;
mod help_window;
mod hover;
mod input;
mod jp_font;
mod layer_panel;
mod layer_status;
mod name_filter;
mod nearby;
mod notice;
mod parallel;
mod print;
mod probe;
mod properties;
mod properties_bind;
mod properties_dimension;
mod properties_edit;
mod properties_narrow;
mod properties_panel;
mod properties_text;
mod recent;
mod render;
mod resolved;
mod ribbon;
mod selection;
mod selection_totals;
mod session;
mod settings;
mod shortcuts;
mod side_column;
mod snap;
mod snap_list;
mod status_toggle;
mod storage;
#[cfg(test)]
mod test_util;
mod text_editor;
mod tools;
mod trace;
#[cfg(test)]
mod ui_snapshot;
mod unseen;
mod view_history;
mod viewport;

/// アプリの ID。`.desktop`・アイコン名・Wayland の app_id・X11 の WM_CLASS を同じ名前にする
/// （`packaging/linux/`、ADR-0065）。違うと、タスクバーで窓とアプリの一覧が結び付かない。
const APP_ID: &str = "ymcad";

/// ウィンドウのアイコン（X11 で使う。Wayland は app_id に合う `.desktop` のアイコンになる）。
const WINDOW_ICON_PNG: &[u8] = include_bytes!("../../../packaging/linux/icons/png/ymcad-256.png");

/// 埋め込んだアイコンを読む。読めなくても起動は続ける（読めることはテストで確かめる）。
fn window_icon() -> Option<egui::IconData> {
    eframe::icon_data::from_png_bytes(WINDOW_ICON_PNG).ok()
}

fn main() -> eframe::Result<()> {
    let file = match cli::parse(std::env::args_os().skip(1)) {
        Ok(cli::Command::Run { file }) => file,
        Ok(cli::Command::Help) => {
            println!("{}", cli::USAGE);
            return Ok(());
        }
        Ok(cli::Command::Version) => {
            println!("{}", cli::VERSION);
            return Ok(());
        }
        Err(e) => {
            eprintln!("ymcad: {e}\n\n{}", cli::USAGE);
            std::process::exit(2);
        }
    };
    let storage = app::Storage::open(storage::Places::from_env(|name| std::env::var_os(name)));
    let window = storage.settings();
    // rfd がファイルダイアログを出せなかったことを拾うため（ADR-0047）。
    file_dialog::install_logger();
    let mut viewport = egui::ViewportBuilder::default()
        .with_app_id(APP_ID)
        .with_inner_size([window.window_width, window.window_height])
        .with_maximized(window.maximized)
        .with_min_inner_size(settings::MIN_WINDOW)
        .with_title("ymcad");
    if let Some(icon) = window_icon() {
        viewport = viewport.with_icon(icon);
    }
    let mut options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    render::raise_limits(&mut options.wgpu_options.wgpu_setup);

    eframe::run_native(
        APP_ID,
        options,
        Box::new(|cc| {
            // egui の同梱フォントは CJK グリフを持たないため、日本語 UI には必須。
            // 読み込めなくても起動は続行し、ステータスバーで警告する。
            let font = jp_font::install(&cc.egui_ctx)
                .map(|f| format!("{} (face {})", f.path.display(), f.index));
            let missing_font = font.is_none();
            let mut app = app::CadApp::new(font);
            app.use_storage(storage);
            let setting = std::env::var("YMCAD_GPU").ok();
            let device = cc.wgpu_render_state.as_ref();
            if let Some(state) = device {
                let limit = render::TriangleLimit::new(&state.device);
                cc.egui_ctx.add_plugin(limit);
            }
            let name = device.map_or("wgpu なし".to_owned(), |s| s.adapter.get_info().name);
            let is_on_gpu = device.is_some_and(|state| {
                let kind = state.adapter.get_info().device_type;
                render::wants_gpu(setting.as_deref(), kind) && app.use_gpu(state)
            });
            // 絵や速さがおかしいときに、どちらの描き方かを確かめられるように（ADR-0092）。
            let way = if is_on_gpu {
                "GPU"
            } else {
                "今までの描き方"
            };
            eprintln!("ymcad: 図面の描画: {way}（{name}）");
            if let Some(file) = file {
                app.open_path(&file);
            }
            if missing_font {
                eprintln!("ymcad: {}", jp_font::MISSING_MESSAGE);
                app.report_error(jp_font::MISSING_MESSAGE);
            }
            Ok(Box::new(app))
        }),
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn window_icon_is_embedded_and_readable() {
        let icon = super::window_icon().expect("PNG が読める");
        assert_eq!((icon.width, icon.height), (256, 256));
    }
}
