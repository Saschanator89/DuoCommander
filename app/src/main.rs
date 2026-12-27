#![cfg_attr(not(test), windows_subsystem = "windows")]

mod app;
mod dialogs;
mod icon;
mod middle;
mod pane;
mod pane_view;
mod preview_view;
#[cfg(debug_assertions)]
mod script;
mod theme;
mod thumbs;
mod title;
mod tools;

use duo_core::settings;
use eframe::egui;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

fn main() {
    let path = settings::default_path();
    let (mut loaded, note) = match &path {
        Some(p) => settings::load(p),
        None => (
            settings::Settings::default(),
            Some("Der Einstellungsordner %APPDATA% fehlt. Einstellungen werden nicht gespeichert.".into()),
        ),
    };
    loaded.start_at_drives();
    // Der Startordner wäre sonst die ganze Laufzeit über gesperrt.
    if let Some(root) = std::env::var_os("SystemRoot") {
        let _ = std::env::set_current_dir(root);
    }

    std::thread::spawn(duo_core::archive::clean_temp);

    const ICON: usize = 64;
    let viewport = egui::ViewportBuilder::default()
        .with_title("DuoCommander")
        .with_inner_size(loaded.window)
        .with_min_inner_size([674.0, 432.0])
        .with_maximized(loaded.maximized)
        // Die Titelleiste zeichnet das Programm selbst.
        .with_decorations(false)
        .with_icon(egui::IconData {
            rgba: icon::draw(ICON),
            width: ICON as u32,
            height: ICON as u32,
        });
    #[cfg(debug_assertions)]
    let viewport = viewport.with_active(std::env::var_os("DUO_SCRIPT").is_none());
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    let result = eframe::run_native(
        "DuoCommander",
        options,
        Box::new(move |cc| {
            if let Ok(RawWindowHandle::Win32(h)) = cc.window_handle().map(|h| h.as_raw()) {
                let ctx = cc.egui_ctx.clone();
                duo_core::title_bar::take_over(h.hwnd.get(), move || ctx.request_repaint());
            }
            Ok(Box::new(app::App::new(&cc.egui_ctx, loaded, path, note)))
        }),
    );
    if let Err(e) = result {
        duo_core::open::error_box(&format!(
            "DuoCommander konnte nicht starten. Meist fehlt ein aktueller Grafiktreiber mit OpenGL.\n\n{e}"
        ));
    }
}
