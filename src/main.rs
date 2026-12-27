#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[macro_use]
mod i18n;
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
    i18n::set(i18n::Language::Auto);
    match tray::instance() {
        tray::Instance::First => {}
        tray::Instance::Shown => return Ok(()),
        tray::Instance::Stuck => {
            let text =
                t!("Solera ya está abierta, pero no responde. Ciérrala desde el Administrador de tareas y vuelve a abrirla.");
            rfd::MessageDialog::new().set_title("Solera").set_description(text).show();
            return Ok(());
        }
    }
    startup::repair();
    let hidden = cfg!(windows) && std::env::args().any(|a| a == startup::HIDDEN);
    // El antivirus o una copia que aún se cierra pueden tener el archivo ocupado un momento.
    let mut state = state::State::load(&dir);
    for _ in 0..10 {
        if state.is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
        state = state::State::load(&dir);
    }
    let state = match state {
        Ok(state) => state,
        Err(e) => {
            let text = tf!("No pude leer los datos de Solera: {0}", e);
            rfd::MessageDialog::new().set_level(rfd::MessageLevel::Error).set_title("Solera").set_description(text).show();
            return Ok(());
        }
    };
    i18n::set(state.settings.language);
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
        let text = tf!("No pude iniciar la interfaz gráfica.\n\n{0}", e);
        rfd::MessageDialog::new().set_level(rfd::MessageLevel::Error).set_title("Solera").set_description(text).show();
    }
    // Aquí ya no queda icono ni motor. La copia nueva espera a que este proceso termine.
    let reopen = REOPEN.load(Ordering::Relaxed);
    if reopen > 0 {
        let hidden = (reopen == 2).then_some(startup::HIDDEN);
        if let Err(e) = std::process::Command::new(me).args(hidden).spawn() {
            let text = tf!("Solera se actualizó, pero no pude volver a abrirla: {0}", e);
            rfd::MessageDialog::new().set_title("Solera").set_description(text).show();
        }
    }
    result
}
