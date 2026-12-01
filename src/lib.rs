pub mod app;
pub mod folder;
pub mod history;
pub mod media;
pub mod pano;
pub mod state;
#[cfg(feature = "video")]
pub mod video;
#[cfg(feature = "video")]
pub mod video_ui;
pub mod viewport;

use app::ViewAlphaApp;
use eframe::egui;
use state::{AppState, StartupWindowMode};
use std::path::PathBuf;

pub fn run_app(enable_builtin_video: bool) -> eframe::Result {
    let initial_target = std::env::args_os().nth(1).map(PathBuf::from);
    let state = AppState::load_default();
    let startup_mode = state.settings.startup_window_mode;
    let app_name = if enable_builtin_video {
        "ViewAlpha Video"
    } else {
        "ViewAlpha"
    };

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(app_name)
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([320.0, 240.0])
            .with_maximized(startup_mode == StartupWindowMode::Maximized)
            .with_fullscreen(startup_mode == StartupWindowMode::Fullscreen)
            .with_drag_and_drop(true),
        ..Default::default()
    };

    eframe::run_native(
        app_name,
        native_options,
        Box::new(move |cc| {
            Ok(Box::new(ViewAlphaApp::new(
                cc,
                initial_target,
                state,
                enable_builtin_video,
            )))
        }),
    )
}
