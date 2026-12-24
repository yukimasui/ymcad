//! ymcad — AutoCAD ライクな 2D CAD。
//!
//! 起動方法は README を参照。Wayland で不調な場合は `WAYLAND_DISPLAY= cargo run` で
//! X11 (XWayland) にフォールバックできる（`WINIT_UNIX_BACKEND` は winit 0.30 で廃止済み）。

// 図面座標は f64。f32 への縮小は viewport.rs の変換関数だけに閉じ込める。
#![forbid(unsafe_code)]

mod app;
mod cli;
mod cmdline;
mod command_label;
mod component_panel;
mod context_menu;
mod drafting;
mod editing;
mod file_dialog;
mod file_ops;
mod grips;
mod hover;
mod input;
mod jp_font;
mod layer_panel;
mod properties;
mod properties_bind;
mod properties_edit;
mod properties_panel;
mod recent;
mod render;
mod resolved;
mod ribbon;
mod selection;
mod session;
mod settings;
mod shortcuts;
mod snap;
mod storage;
#[cfg(test)]
mod test_util;
mod tools;
#[cfg(test)]
mod ui_snapshot;
mod viewport;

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
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([window.window_width, window.window_height])
            .with_maximized(window.maximized)
            .with_min_inner_size(settings::MIN_WINDOW)
            .with_title("ymcad"),
        ..Default::default()
    };

    eframe::run_native(
        "ymcad",
        options,
        Box::new(|cc| {
            // egui の同梱フォントは CJK グリフを持たないため、日本語 UI には必須。
            // 読み込めなくても起動は続行し、ステータスバーで警告する。
            let font = jp_font::install(&cc.egui_ctx)
                .map(|f| format!("{} (face {})", f.path.display(), f.index));
            let mut app = app::CadApp::new(font);
            app.use_storage(storage);
            if let Some(file) = file {
                app.open_path(&file);
            }
            Ok(Box::new(app))
        }),
    )
}
