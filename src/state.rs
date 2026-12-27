//! Lo que Solera recuerda entre aperturas.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::{fs, io};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::catalog::{self, App};
use crate::i18n::Language;
use crate::release::Release;
use crate::rules::{Days, Mode};

const HISTORY: usize = 200;

/// Qué se avisa en Windows. Dentro de Solera se ve todo siempre.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Notices {
    #[default]
    All,
    /// Versiones nuevas y fallos, sin lo que salió bien.
    Important,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub days: Days,
    /// Apagado, Solera informa y avisa, pero no instala nada por su cuenta.
    pub automatic: bool,
    pub to_tray: bool,
    /// Muestra las apps personales.
    pub personal: bool,
    pub language: Language,
    pub notices: Notices,
    /// Tamaño de la interfaz, en porcentaje.
    pub zoom: u32,
    /// Dónde se colocan las apps nuevas de un solo archivo. `None`: `%LOCALAPPDATA%\Programs`.
    pub folder: Option<PathBuf>,
}

pub const ZOOMS: [u32; 4] = [90, 100, 110, 125];

impl Default for Settings {
    fn default() -> Self {
        Self {
            days: Days::default(),
            automatic: true,
            to_tray: true,
            personal: false,
            language: Language::default(),
            notices: Notices::default(),
            zoom: 100,
            folder: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Failure {
    pub version: String,
    pub at: i64,
    pub text: String,
}

/// Huella del archivo colocado. Si cambia, ya no se sabe qué versión es.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Placed {
    pub version: String,
    size: u64,
    modified: u64,
}

impl Placed {
    fn stamp(path: &Path) -> Option<(u64, u64)> {
        let data = fs::metadata(path).ok()?;
        let modified = data.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
        Some((data.len(), modified.as_millis() as u64))
    }

    pub fn new(version: &str, path: &Path) -> Option<Self> {
        let (size, modified) = Self::stamp(path)?;
        Some(Self { version: version.to_owned(), size, modified })
    }

    pub fn matches(&self, path: &Path) -> bool {
        Self::stamp(path) == Some((self.size, self.modified))
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Memory {
    pub mode: Mode,
    pub skipped: Vec<String>,
    /// Última versión de la que se avisó.
    pub notified: Option<String>,
    /// Ejecutable de la copia portable.
    pub located: Option<PathBuf>,
    /// Lo que Solera colocó, por si el programa no declara bien su versión.
    pub placed: Option<Placed>,
    /// SHA-256 visto la primera vez en cada archivo. Si cambia, alguien reemplazó el archivo.
    pub digests: BTreeMap<String, String>,
    pub releases: Vec<Release>,
    pub checked: i64,
    pub failure: Option<Failure>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mark {
    Good,
    Bad,
    Note,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub at: i64,
    pub app: String,
    pub text: String,
    pub mark: Mark,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub settings: Settings,
    pub custom: Vec<App>,
    /// Apps incluidas que se quitaron de la lista.
    pub hidden: Vec<String>,
    pub memory: BTreeMap<String, Memory>,
    pub history: Vec<Event>,
}

/// Lo mínimo para reconstruir una app en otro equipo. Sin argumentos ni claves: quien pasa la lista no decide cómo se instala.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Shared {
    repo: String,
    repo_id: u64,
    #[serde(default)]
    about: String,
    #[serde(default)]
    file: String,
    #[serde(default)]
    installer: bool,
}

#[derive(Serialize, Deserialize)]
struct List {
    solera: u32,
    apps: Vec<Shared>,
}

fn write(path: &Path, text: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let temp = path.with_extension("nuevo");
    let mut file = fs::File::create(&temp)?;
    file.write_all(text.as_bytes())?;
    // Sin esto, un corte de luz puede dejar el archivo vacío.
    file.sync_all()?;
    drop(file);
    fs::rename(temp, path)
}

/// Parte de los valores por defecto y toma cada campo que se entienda.
fn patch<T: Default + Serialize + DeserializeOwned>(saved: &Value) -> T {
    let mut done = T::default();
    for (key, value) in saved.as_object().into_iter().flatten() {
        let Ok(mut all) = serde_json::to_value(&done) else { continue };
        all[key.as_str()] = value.clone();
        done = serde_json::from_value(all).unwrap_or(done);
    }
    done
}

impl State {
    /// Un fallo de lectura se devuelve: empezar de cero borraría la lista al guardar.
    pub fn load(dir: &Path) -> io::Result<Self> {
        let path = dir.join("solera.json");
        let text = match fs::read(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            bytes => String::from_utf8_lossy(&bytes?).into_owned(),
        };
        if let Ok(state) = serde_json::from_str(&text) {
            return Ok(state);
        }
        // Se guarda una copia y se rescata lo que se entienda, por ejemplo si lo escribió una versión más nueva.
        let when = std::time::UNIX_EPOCH.elapsed().map_or(0, |t| t.as_secs());
        fs::copy(&path, path.with_extension(format!("{when}.roto")))?;
        Ok(serde_json::from_str(&text).map_or_else(|_| Self::default(), |saved| Self::rescue(&saved)))
    }

    fn rescue(saved: &Value) -> Self {
        fn each<T: DeserializeOwned>(list: &Value) -> Vec<T> {
            list.as_array().into_iter().flatten().filter_map(|v| T::deserialize(v).ok()).collect()
        }
        // De un tipo de instalador desconocido solo se sabe que hay que seguirlo a mano.
        let custom = saved["custom"].as_array().into_iter().flatten().filter_map(|app| {
            App::deserialize(app).ok().or_else(|| {
                let mut app = app.clone();
                *app.get_mut("kind")? = "visible".into();
                App::deserialize(app).ok()
            })
        });
        let memory = saved["memory"].as_object().into_iter().flatten();
        Self {
            settings: patch(&saved["settings"]),
            custom: custom.collect(),
            hidden: each(&saved["hidden"]),
            memory: memory.map(|(id, m)| (id.clone(), patch(m))).collect(),
            history: each(&saved["history"]),
        }
    }

    pub fn save(&self, dir: &Path) -> io::Result<()> {
        write(&dir.join("solera.json"), &serde_json::to_string_pretty(self)?)
    }

    pub fn apps(&self) -> Vec<App> {
        let shown = |a: &App| !self.hidden.contains(&a.id);
        catalog::builtin().into_iter().filter(shown).chain(self.custom.iter().cloned()).collect()
    }

    pub fn log(&mut self, at: i64, app: &str, text: impl Into<String>, mark: Mark) {
        self.history.insert(0, Event { at, app: app.into(), text: text.into(), mark });
        self.history.truncate(HISTORY);
    }

    pub fn add(&mut self, app: App) {
        if let Some(known) = catalog::builtin().into_iter().find(|a| a.repo_id == app.repo_id) {
            self.hidden.retain(|id| *id != known.id);
        } else if !self.custom.iter().any(|a| a.repo_id == app.repo_id) {
            self.custom.push(app);
        }
    }

    /// La app deja de gestionarse. No se desinstala.
    pub fn remove(&mut self, id: &str) {
        if catalog::builtin().iter().any(|a| a.id == id) {
            self.hidden.push(id.to_owned());
        }
        self.custom.retain(|a| a.id != id);
        // Si vuelve a la lista se reconoce la copia que ya está puesta, y se recuerdan los SHA-256 vistos.
        if let Some(old) = self.memory.remove(id) {
            let located = old.located.filter(|p| p.is_file());
            let placed = old.placed.filter(|_| located.is_some());
            self.memory.insert(id.to_owned(), Memory { located, placed, digests: old.digests, ..Memory::default() });
        }
    }

    pub fn export(&self, path: &Path) -> io::Result<()> {
        let shared = |a: App| {
            let file = if a.custom { a.update.first().cloned().unwrap_or_default() } else { String::new() };
            let installer = a.custom && a.kind != catalog::Kind::Portable;
            let about = if a.custom && a.about != a.repo { a.about } else { String::new() };
            Shared { repo: a.repo, repo_id: a.repo_id, about, file, installer }
        };
        let list = List { solera: 1, apps: self.apps().into_iter().filter(|a| !a.personal).map(shared).collect() };
        write(path, &serde_json::to_string_pretty(&list)?)
    }

    /// Añade las apps de una lista y dice cuántas. No instala nada.
    pub fn import(&mut self, text: &str) -> Result<usize, String> {
        let list: List = serde_json::from_str(text).map_err(|_| t!("Ese archivo no es una lista de Solera."))?;
        if list.solera != 1 {
            return Err(t!("Esa lista es de una versión más nueva de Solera.").into());
        }
        let before = self.apps().len();
        for s in list.apps.into_iter().take(200) {
            let Some(repo) = catalog::parse_repo(&s.repo) else { continue };
            let known = catalog::builtin().into_iter().any(|a| a.repo_id == s.repo_id);
            let plain = !s.file.contains(['/', '\\']) && catalog::candidates(std::slice::from_ref(&s.file)).len() == 1;
            if known || plain {
                self.add(catalog::custom(&repo, s.repo_id, &s.about, "{v}", &s.file, s.installer));
            }
        }
        Ok(self.apps().len() - before)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_travels_to_another_computer() {
        let dir = std::env::temp_dir().join(format!("solera-lista-{}", std::process::id()));
        let mut mine = State::default();
        mine.add(catalog::custom("x/app", 7, "Una app", "1.2.0", "app-1.2.0-setup.exe", true));
        mine.remove("zed");
        let path = dir.join("lista.json");
        mine.export(&path).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        let mut theirs = State { hidden: vec!["aeri".into()], ..State::default() };
        assert_eq!(theirs.import(&text), Ok(2), "la propia y Aeri, que estaba quitada");
        assert_eq!(theirs.custom, mine.custom);
        assert_eq!(theirs.import(&text), Ok(0));
        assert!(!text.contains("rays-tuner"), "lo personal no se comparte");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_foreign_list_cannot_choose_how_things_run() {
        let text = r#"{"solera":1,"apps":[{"repo":"x/a","repo_id":1,"file":"..\\a.exe"},{"repo":"mal","repo_id":2,"file":"a.exe"},
            {"repo":"x/b","repo_id":3,"file":"b.ps1"},{"repo":"x/c","repo_id":4,"file":"c.exe","installer":true,"args":["/x"],"key":"zed"}]}"#;
        let mut state = State::default();
        assert_eq!(state.import(text), Ok(1));
        assert_eq!(
            (state.custom[0].args.len(), state.custom[0].key.as_str(), state.custom[0].kind),
            (0, "", catalog::Kind::Visible)
        );
        assert!(state.import("{}").is_err());
    }

    #[test]
    fn a_broken_file_is_kept_aside() {
        let dir = std::env::temp_dir().join(format!("solera-roto-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("solera.json"), "{").unwrap();
        assert!(State::load(&dir).unwrap().custom.is_empty());
        assert!(fs::read_dir(&dir).unwrap().any(|f| f.unwrap().path().extension().is_some_and(|e| e == "roto")));
        let mut state = State::default();
        state.settings.automatic = false;
        state.save(&dir).unwrap();
        assert!(!State::load(&dir).unwrap().settings.automatic);
        // Un valor que esta versión no conoce no arrastra al resto.
        state.hidden = vec!["zed".into()];
        state.settings.zoom = 125;
        state.custom.push(catalog::custom("x/app", 7, "", "1.2.0", "app-setup.exe", true));
        let mut memory = Memory { skipped: vec!["1.0.0".into()], mode: Mode::Now, ..Memory::default() };
        memory.digests.insert("1.0.0/a.exe".into(), "f".repeat(64));
        state.memory.insert("zed".into(), memory);
        state.save(&dir).unwrap();
        let path = dir.join("solera.json");
        let text = fs::read_to_string(&path).unwrap().replace("\"auto\"", "\"klingon\"").replace("\"now\"", "\"weekly\"");
        let text = text.replace("\"visible\"", "\"appimage\"");
        assert!(text.contains("klingon") && text.contains("weekly") && text.contains("appimage"));
        fs::write(&path, text).unwrap();
        let state = State::load(&dir).unwrap();
        assert_eq!((state.settings.automatic, state.settings.zoom, state.hidden.len()), (false, 125, 1));
        let zed = &state.memory["zed"];
        assert_eq!((zed.digests.len(), zed.skipped.len(), zed.mode, state.custom.len()), (1, 1, Mode::General, 1));
        // Los ajustes de la 0.2.2 no traen los campos nuevos.
        fs::write(&path, r#"{"settings":{"days":{"notify":2,"install":4},"automatic":false}}"#).unwrap();
        let settings = State::load(&dir).unwrap().settings;
        assert_eq!((settings.days.install, settings.zoom, settings.automatic), (4, 100, false));
        fs::remove_dir_all(dir).unwrap();
    }
}
