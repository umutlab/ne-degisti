#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;

use eframe::egui;
use std::path::{Path, PathBuf};

fn main() -> eframe::Result {
    ne_degisti::sandbox::preload_system_libraries();
    let mut args = std::env::args_os().skip(1).peekable();
    if args
        .peek()
        .is_some_and(|a| a == ne_degisti::extract::WORKER_FLAG)
    {
        if let Some(path) = args.nth(1) {
            ne_degisti::extract::run_worker(Path::new(&path));
        }
        return Ok(());
    }
    // `ne-degisti.exe eski.pdf yeni.pdf` (or files dropped onto the .exe).
    let files: Vec<PathBuf> = args.map(PathBuf::from).take(2).collect();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1100.0, 720.0])
            .with_min_inner_size([720.0, 420.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native(
        "Ne Değişti",
        options,
        Box::new(|cc| Ok(Box::new(app::App::new(cc, files)))),
    )
}
