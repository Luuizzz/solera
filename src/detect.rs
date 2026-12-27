//! Qué copia de cada app hay en el equipo y de qué forma está puesta.
//! Instalar encima de una portable la rompería, así que una copia que no se reconoce no se toca.

use std::path::{Path, PathBuf};

use crate::catalog::{App, Kind};
use crate::release::Form;
use crate::state::{Memory, Placed};
use crate::system::{self, Entry, Process};
use crate::version;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Copy {
    pub version: String,
    pub form: Form,
    /// Carpeta de la app. En una portable, la que se mueve entera.
    pub root: PathBuf,
    pub exe: PathBuf,
    pub machine: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found {
    pub copy: Option<Copy>,
    /// Lo que conviene saber de esa copia, o por qué no se gestiona.
    pub note: Option<String>,
    /// Hay algo que no se reconoce: no instalar ni actualizar.
    pub hands_off: bool,
}

fn squash(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

fn registered(app: &App, entries: &[Entry]) -> Option<Copy> {
    let same = |e: &&Entry| {
        // Un archivo suelto no se registra en Windows: quien lleve ese nombre es otro programa.
        let named = app.custom && app.kind != Kind::Portable;
        if app.key.is_empty() { named && squash(&e.name) == squash(&app.name) } else { e.key.eq_ignore_ascii_case(&app.key) }
    };
    let e = entries.iter().find(same)?;
    let exe = if e.exe.extension().is_some_and(|x| x.eq_ignore_ascii_case("exe")) { e.exe.clone() } else { e.dir.join(&app.exe) };
    let version = version::clean(&e.version).to_owned();
    Some(Copy { version, form: Form::Installed, root: e.dir.clone(), exe, machine: e.machine })
}

/// Versión que declara el paquete de Velopack que está en uso.
fn velopack_version(root: &Path) -> Option<String> {
    let text = std::fs::read_to_string(root.join("current").join("sq.version")).ok()?;
    let from = text.find("<version>")? + "<version>".len();
    Some(text[from..].split('<').next()?.trim().to_owned())
}

/// Reconoce una copia portable por las marcas que deja cada app.
pub fn portable(app: &App, exe: &Path, placed: Option<&Placed>) -> Result<Copy, String> {
    if !exe.is_file() {
        return Err(tf!("La copia portable ya no está en {0}.", exe.display()));
    }
    let dir = exe.parent().ok_or(t!("No entiendo esa ruta."))?.to_owned();
    let unknown = || tf!("No reconozco la copia de {0}. No la toco para no romperla.", dir.display());
    if app.portable.is_empty() {
        return Err(unknown());
    }
    let (root, version) = match (app.kind, app.id.as_str()) {
        (Kind::Portable, _) => (dir.clone(), system::file_version(exe)),
        (Kind::Velopack, _) => {
            let root = [Some(dir.as_path()), dir.parent()].into_iter().flatten().find(|d| d.join("Update.exe").is_file());
            let root = root.filter(|d| d.join(".portable").is_file()).ok_or_else(unknown)?;
            (root.to_owned(), velopack_version(root))
        }
        (_, "aeri") if dir.join("portable.txt").is_file() => (dir.clone(), system::file_version(exe)),
        _ => return Err(unknown()),
    };
    // Muchos programas declaran una versión fija o ninguna: manda la que puso Solera.
    let known = placed.filter(|p| app.kind == Kind::Portable && p.matches(exe)).map(|p| p.version.clone());
    let version =
        known.or(version).filter(|v| version::is_version(v)).ok_or(t!("No pude leer la versión de la copia portable."))?;
    Ok(Copy { version, form: Form::Portable, root, exe: exe.to_owned(), machine: false })
}

/// La copia de Solera que está abierta.
pub fn this(version: String) -> Found {
    let exe = system::me().to_owned();
    let root = exe.parent().map(Path::to_owned).unwrap_or_default();
    Found { copy: Some(Copy { version, form: Form::Portable, root, exe, machine: false }), ..Found::default() }
}

/// `located` es la portable que se señaló a mano o que se vio abierta alguna vez.
pub fn find(app: &App, entries: &[Entry], processes: &[Process], memory: Option<&Memory>) -> (Found, Option<PathBuf>) {
    let (located, placed) = memory.map_or((None, None), |m| (m.located.as_deref(), m.placed.as_ref()));
    let registered = registered(app, entries);
    if let Some(path) = located {
        let mut found = match portable(app, path, placed) {
            Ok(copy) => Found { copy: Some(copy), ..Found::default() },
            Err(note) => Found { copy: None, note: Some(note), hands_off: true },
        };
        if let Some(other) = registered.filter(|_| found.copy.is_some()) {
            found.note = Some(tf!("También está instalada, en la {0}. Aquí gestiono la portable.", other.version));
        }
        return (found, None);
    }
    let elsewhere = |p: &&Process| {
        let mine = |path: &PathBuf| registered.as_ref().is_none_or(|r| !system::inside(path, &r.root));
        !app.exe.is_empty() && p.name == app.exe.to_lowercase() && p.path.as_ref().is_some_and(mine)
    };
    let running = processes.iter().find(elsewhere).and_then(|p| p.path.clone());
    let running = running.or_else(|| {
        let known = (app.id == "rays-tuner").then(|| system::starts_at_login("RaysTuner")).flatten();
        known.filter(|p| p.is_file())
    });
    if let Some(copy) = registered {
        let note = running.map(|p| tf!("Hay otra copia abierta en {0}. Aquí gestiono la instalada.", p.display()));
        return (Found { copy: Some(copy), note, hands_off: false }, None);
    }
    match running.map(|path| (portable(app, &path, placed), path)) {
        Some((Ok(copy), path)) => (Found { copy: Some(copy), ..Found::default() }, Some(path)),
        Some((Err(note), _)) => (Found { copy: None, note: Some(note), hands_off: true }, None),
        None => (Found::default(), None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog;
    use std::fs;

    fn app(id: &str) -> App {
        catalog::builtin().into_iter().find(|a| a.id == id).unwrap()
    }

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("solera-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("current")).unwrap();
        dir
    }

    #[test]
    fn a_velopack_portable_is_told_apart_from_an_install() {
        let dir = folder("velo");
        let exe = dir.join("current").join("rustyfiles.exe");
        fs::write(&exe, "").unwrap();
        fs::write(dir.join("Update.exe"), "").unwrap();
        fs::write(dir.join("current").join("sq.version"), "<package><version>1.3.2</version></package>").unwrap();
        assert!(portable(&app("rustyfiles"), &exe, None).is_err(), "sin la marca no es portable");
        fs::write(dir.join(".portable"), "").unwrap();
        let copy = portable(&app("rustyfiles"), &exe, None).unwrap();
        assert_eq!((copy.version.as_str(), copy.form, copy.root), ("1.3.2", Form::Portable, dir.clone()));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn unknown_copies_are_left_alone() {
        let dir = folder("rara");
        let exe = dir.join("Zed.exe");
        fs::write(&exe, "").unwrap();
        let running = [Process { name: "zed.exe".into(), path: Some(exe) }];
        let (found, learned) = find(&app("zed"), &[], &running, None);
        assert!(found.hands_off && found.copy.is_none() && learned.is_none());
        let entry = Entry { key: app("zed").key, version: "1.34.0+stable.9".into(), dir: r"C:\Zed".into(), ..Entry::default() };
        let (found, _) = find(&app("zed"), &[entry], &running, None);
        assert_eq!(found.copy.as_ref().unwrap().version, "1.34.0");
        assert!(found.note.is_some() && !found.hands_off, "manda la instalada");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_program_without_its_version_is_known_by_who_placed_it() {
        let dir = folder("placed");
        let exe = dir.join("tool.exe");
        fs::write(&exe, "uno").unwrap();
        let app = catalog::custom("x/tool", 7, "", "1.2.0", "tool.exe", false);
        let placed = Placed::new("1.2.0", &exe).unwrap();
        assert!(portable(&app, &exe, None).is_err());
        assert_eq!(portable(&app, &exe, Some(&placed)).unwrap().version, "1.2.0");
        fs::write(&exe, "otro").unwrap();
        assert!(portable(&app, &exe, Some(&placed)).is_err(), "si alguien lo cambia ya no se sabe");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_lost_portable_is_not_replaced_by_an_install() {
        let memory = Memory { located: Some("/no/existe/ytm-rs.exe".into()), ..Memory::default() };
        let (found, _) = find(&app("aeri"), &[], &[], Some(&memory));
        assert!(found.hands_off && found.note.unwrap().contains("ya no está"));
    }
}
