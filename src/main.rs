#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod folder;
mod history;
mod media;
mod pano;
mod state;
mod viewport;

use app::ViewAlphaApp;
use eframe::egui;
use state::{AppState, StartupWindowMode};
use std::path::PathBuf;

fn main() -> eframe::Result {
    let initial_target = std::env::args_os().nth(1).map(PathBuf::from);
    let state = AppState::load_default();
    let startup_mode = state.settings.startup_window_mode;

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("ViewAlpha")
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([320.0, 240.0])
            .with_maximized(startup_mode == StartupWindowMode::Maximized)
            .with_fullscreen(startup_mode == StartupWindowMode::Fullscreen)
            .with_drag_and_drop(true),
        ..Default::default()
    };

    eframe::run_native(
        "ViewAlpha",
        native_options,
        Box::new(move |cc| Ok(Box::new(ViewAlphaApp::new(cc, initial_target, state)))),
    )
}
