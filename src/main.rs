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

use eframe::egui::ViewportBuilder;

fn main() -> eframe::Result {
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
    result
}
