#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod catalog;
mod detect;
mod engine;
mod install;
mod net;
mod own;
mod release;
mod rules;
mod startup;
mod state;
mod system;
mod theme;
mod tray;
mod version;
mod widgets;
mod window;

use std::sync::atomic::{AtomicU8, Ordering};

use eframe::egui::ViewportBuilder;

/// Volver a abrirse al salir, tras actualizarse: 1 con ventana, 2 en la bandeja.
pub static REOPEN: AtomicU8 = AtomicU8::new(0);

fn main() -> eframe::Result {
    let me = system::me();
    let dirs = directories::ProjectDirs::from("", "", "Solera");
    let dir = dirs.map_or_else(|| "Solera".into(), |d| d.data_local_dir().to_owned());
    match tray::instance() {
        tray::Instance::First => {}
        tray::Instance::Shown => return Ok(()),
        tray::Instance::Stuck => {
            let text = "Solera ya está abierta, pero no responde. Ciérrala desde el Administrador de tareas y vuelve a abrirla.";
            rfd::MessageDialog::new().set_title("Solera").set_description(text).show();
            return Ok(());
        }
    }
    startup::repair();
    let hidden = cfg!(windows) && std::env::args().any(|a| a == startup::HIDDEN);
    let state = state::State::load(&dir);
    let viewport = ViewportBuilder::default()
        .with_title("Solera")
        .with_app_id("solera")
        .with_inner_size([980.0, 700.0])
        .with_min_inner_size([760.0, 480.0])
        .with_icon(eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).expect("icono incluido"))
        .with_decorations(false);
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    let result =
        eframe::run_native("Solera", options, Box::new(move |cc| Ok(Box::new(app::Solera::new(cc, hidden, dir, state)))));
    // En Windows no hay consola: sin este aviso la app se cerraría sin explicación.
    if let Err(e) = &result {
        let text = format!("No pude iniciar la interfaz gráfica.\n\n{e}");
        rfd::MessageDialog::new().set_level(rfd::MessageLevel::Error).set_title("Solera").set_description(text).show();
    }
    // Aquí ya no queda icono ni motor. La copia nueva espera a que este proceso termine.
    let reopen = REOPEN.load(Ordering::Relaxed);
    if reopen > 0 {
        let hidden = (reopen == 2).then_some(startup::HIDDEN);
        if let Err(e) = std::process::Command::new(me).args(hidden).spawn() {
            let text = format!("Solera se actualizó, pero no pude volver a abrirla: {e}");
            rfd::MessageDialog::new().set_title("Solera").set_description(text).show();
        }
    }
    result
}
