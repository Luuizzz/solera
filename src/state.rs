//! Lo que Solera recuerda entre aperturas.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::{fs, io};

use serde::{Deserialize, Serialize};

use crate::catalog::{self, App};
use crate::release::Release;
use crate::rules::{Days, Mode};

const HISTORY: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub days: Days,
    /// Apagado, Solera informa y avisa, pero no instala nada por su cuenta.
    pub automatic: bool,
    pub to_tray: bool,
    /// Muestra las apps personales.
    pub personal: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self { days: Days::default(), automatic: true, to_tray: true, personal: false }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Failure {
    pub version: String,
    pub at: i64,
    pub text: String,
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
    fs::write(&temp, text)?;
    fs::rename(temp, path)
}

impl State {
    pub fn load(dir: &Path) -> Self {
        let path = dir.join("solera.json");
        let Ok(text) = fs::read_to_string(&path) else { return Self::default() };
        serde_json::from_str(&text).unwrap_or_else(|_| {
            let _ = fs::rename(&path, path.with_extension("roto"));
            Self::default()
        })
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
        self.memory.remove(id);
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
        let list: List = serde_json::from_str(text).map_err(|_| "Ese archivo no es una lista de Solera.")?;
        if list.solera != 1 {
            return Err("Esa lista es de una versión más nueva de Solera.".into());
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
        assert!(State::load(&dir).custom.is_empty() && dir.join("solera.roto").exists());
        let mut state = State::default();
        state.settings.automatic = false;
        state.save(&dir).unwrap();
        assert!(!State::load(&dir).settings.automatic);
        fs::remove_dir_all(dir).unwrap();
    }
}
