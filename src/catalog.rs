//! Las apps que Solera sabe gestionar.

use std::cmp::Ordering;

use serde::{Deserialize, Serialize};

use crate::version;

/// Cómo se aplica una versión nueva.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Inno,
    /// Paquete `.nupkg` que aplica el `Update.exe` de la propia app.
    Velopack,
    Nsis,
    Msi,
    /// Un único `.exe` que se sustituye.
    Portable,
    /// Instalador que hay que seguir a mano. Nunca se lanza solo.
    Visible,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct App {
    pub id: String,
    pub name: String,
    pub about: String,
    pub repo: String,
    /// Identificador del repositorio. No cambia aunque otro ocupe el nombre.
    pub repo_id: u64,
    pub kind: Kind,
    /// Nombres del archivo de actualización, con `{v}` en el lugar de la versión.
    pub update: Vec<String>,
    /// Nombres del instalador, si no es el mismo archivo.
    #[serde(default)]
    pub fresh: Vec<String>,
    /// Nombres del archivo para una copia portable. Vacío: no se tocan las portables.
    #[serde(default)]
    pub portable: Vec<String>,
    /// Clave de desinstalación en el registro. Vacía: se busca por nombre.
    #[serde(default)]
    pub key: String,
    /// Nombre del ejecutable principal.
    #[serde(default)]
    pub exe: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub custom: bool,
    /// Va en el apartado plegado y no forma parte de la lista que se comparte.
    #[serde(default)]
    pub personal: bool,
    /// Cuentas a las que su autor anunció que muda el proyecto. Cualquier otra bloquea sus versiones.
    #[serde(default)]
    pub heirs: Vec<String>,
}

/// La propia Solera, que se actualiza con las mismas reglas.
pub const SELF: &str = "solera";

impl App {
    pub fn is_self(&self) -> bool {
        self.id == SELF
    }

    /// Aeri numeró como 2.0.x unas versiones entre la 0.3.4 y la 0.4.0. Su propio actualizador hace esta corrección.
    fn numbered(&self, version: &str) -> String {
        match version::clean(version).strip_prefix("2.0.") {
            Some(rest) if self.id == "aeri" => format!("0.3.4.{rest}"),
            _ => version.to_owned(),
        }
    }

    pub fn compare(&self, a: &str, b: &str) -> Option<Ordering> {
        version::compare(&self.numbered(a), &self.numbered(b))
    }

    /// Es una de las que vienen con Solera.
    pub fn is_known(repo_id: u64) -> bool {
        builtin().iter().any(|a| a.repo_id == repo_id)
    }

    pub fn is_newer(&self, a: &str, b: &str) -> bool {
        self.compare(a, b) == Some(Ordering::Greater)
    }
}

fn list(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

pub fn builtin() -> Vec<App> {
    let app = |id: &str, name: &str, about: &str, repo: &str, repo_id, kind, update: &[&str]| App {
        id: id.into(),
        name: name.into(),
        about: about.into(),
        repo: repo.into(),
        repo_id,
        kind,
        update: list(update),
        fresh: Vec::new(),
        portable: Vec::new(),
        key: String::new(),
        exe: String::new(),
        args: Vec::new(),
        custom: false,
        personal: false,
        heirs: Vec::new(),
    };
    vec![
        App {
            fresh: list(&["rustyfiles-win-Setup.exe"]),
            portable: list(&["rustyfiles-{v}-full.nupkg"]),
            key: "rustyfiles".into(),
            exe: "rustyfiles.exe".into(),
            ..app(
                "rustyfiles",
                "rustyfiles",
                "Explorador de archivos",
                "gelenmedya/rustyfiles",
                1_449_695_486,
                Kind::Velopack,
                &["rustyfiles-{v}-full.nupkg"],
            )
        },
        App {
            portable: list(&["rays-tuner.exe"]),
            exe: "rays-tuner.exe".into(),
            personal: true,
            ..app(
                "rays-tuner",
                "Rays Tuner",
                "Ecualizador de los Moondrop Rays",
                "Luuizzz/rays-tuner",
                1_509_687_084,
                Kind::Portable,
                &["rays-tuner.exe"],
            )
        },
        App {
            portable: list(&["aeri-portable-{v}.zip", "ytm-rs-portable-{v}.zip"]),
            exe: "ytm-rs.exe".into(),
            key: "{6E0B7C4A-2D1F-4C8E-9B3A-7F5D1E2A9C40}_is1".into(),
            ..app(
                "aeri",
                "Aeri",
                "YouTube Music, antes ytm-rs",
                "grapedjuice/ytm-rs",
                1_407_944_554,
                Kind::Inno,
                &["aeri-setup-{v}.exe", "ytm-rs-setup-{v}.exe"],
            )
        },
        App {
            exe: "Zed.exe".into(),
            key: "{2DB0DA96-CA55-49BB-AF4F-64AF36A86712}_is1".into(),
            args: list(&["/MERGETASKS=!desktopicon"]),
            ..app("zed", "Zed", "Editor de código", "zed-industries/zed", 340_547_520, Kind::Inno, &["Zed-x86_64.exe"])
        },
        // Su portable no declara la versión, así que solo se gestiona la instalada.
        App {
            exe: "streamtube.exe".into(),
            key: "{6F1D7C1E-5B7A-4C1D-9A55-2E7A0C3B9F41}_is1".into(),
            args: list(&["/MERGETASKS=!desktopicon"]),
            heirs: list(&["StreamTubeProject"]),
            ..app(
                "streamtube",
                "Stream Tube",
                "Cliente de YouTube",
                "Avaneesh-Inamdar/Stream-Tube-Desktop",
                1_467_880_545,
                Kind::Inno,
                &["StreamTube-{v}-setup.exe"],
            )
        },
        App {
            portable: list(&["solera.exe"]),
            exe: "solera.exe".into(),
            personal: true,
            ..app(SELF, "Solera", "Esta app", "Luuizzz/solera", 1_513_165_706, Kind::Portable, &["solera.exe"])
        },
    ]
}

/// Acepta `dueño/repo` o una dirección de github.com.
pub fn parse_repo(text: &str) -> Option<String> {
    let text = text.trim();
    let text = text.strip_prefix("https://").or_else(|| text.strip_prefix("http://")).unwrap_or(text);
    let path = text.strip_prefix("www.").unwrap_or(text);
    let path = path.strip_prefix("github.com/").unwrap_or(path);
    let mut parts = path.split(['/', '?', '#']);
    let (owner, repo) = (parts.next()?, parts.next()?);
    let repo = repo.strip_suffix(".git").unwrap_or(repo);
    let fits = |s: &str| {
        !s.is_empty()
            && s.len() <= 100
            && !s.starts_with('.')
            && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    };
    (fits(owner) && fits(repo) && !owner.contains('.')).then(|| format!("{owner}/{repo}"))
}

/// Archivos de Windows de 64 bits que Solera sabe instalar, los más probables primero.
pub fn candidates(names: &[String]) -> Vec<String> {
    const OTHERS: [&str; 10] = ["arm64", "aarch64", "arm", "i686", "x86.", "win32", "darwin", "macos", "linux", "debug"];
    let mut found: Vec<String> = names
        .iter()
        .filter(|n| {
            let n = n.to_ascii_lowercase();
            (n.ends_with(".exe") || n.ends_with(".msi")) && !OTHERS.iter().any(|o| n.contains(o))
        })
        .cloned()
        .collect();
    found.sort_by_key(|n| !is_installer(n));
    found
}

pub fn is_installer(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.ends_with(".msi") || n.contains("setup") || n.contains("install")
}

/// Una app añadida por el usuario a partir de un archivo de su último release.
pub fn custom(repo: &str, repo_id: u64, about: &str, version: &str, file: &str, installer: bool) -> App {
    let name = repo.rsplit('/').next().unwrap_or(repo).to_owned();
    let kind = match (file.to_ascii_lowercase().ends_with(".msi"), installer) {
        (true, _) => Kind::Msi,
        (_, true) => Kind::Visible,
        _ => Kind::Portable,
    };
    let update = vec![file.replace(version, "{v}")];
    // Con el nombre que le da su autor se reconoce una copia que ya esté abierta.
    let exe = if file.contains(version) { format!("{name}.exe") } else { file.to_owned() };
    App {
        id: format!("github-{repo_id}"),
        about: if about.trim().is_empty() { repo.to_owned() } else { brief(about) },
        repo: repo.to_owned(),
        repo_id,
        kind,
        portable: if kind == Kind::Portable { update.clone() } else { Vec::new() },
        update,
        fresh: Vec::new(),
        key: String::new(),
        exe: if kind == Kind::Portable { exe } else { String::new() },
        args: Vec::new(),
        custom: true,
        personal: false,
        heirs: Vec::new(),
        name,
    }
}

/// La primera frase de la descripción, para que quepa en una línea.
fn brief(about: &str) -> String {
    const MAX: usize = 80;
    let line = about.lines().find(|l| !l.trim().is_empty()).unwrap_or_default().trim();
    let first = line.split(". ").next().unwrap_or(line).trim_end_matches('.');
    if first.chars().count() <= MAX {
        return first.to_owned();
    }
    let cut: String = first.chars().take(MAX).collect();
    format!("{}…", cut.rsplit_once(' ').map_or(cut.as_str(), |(start, _)| start))
}

/// Tipo de instalador por la marca que deja quien lo empaqueta. Si no se reconoce, no se lanza en silencio.
pub fn sniff(bytes: &[u8]) -> Kind {
    let has = |mark: &[u8]| bytes.windows(mark.len()).any(|w| w == mark);
    if has(b"Inno Setup") {
        Kind::Inno
    } else if has(b"Nullsoft.NSIS") || has(b"NullsoftInst") {
        Kind::Nsis
    } else {
        Kind::Visible
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repositories_are_understood() {
        let ok = Some("zed-industries/zed".to_owned());
        for text in
            ["zed-industries/zed", "https://github.com/zed-industries/zed/releases", " github.com/zed-industries/zed.git "]
        {
            assert_eq!(parse_repo(text), ok, "{text}");
        }
        for text in ["zed", "https://example.com/a/b", "a/../b", "https://github.com/", "a b/c"] {
            assert_eq!(parse_repo(text), None, "{text}");
        }
    }

    #[test]
    fn only_windows_files_are_offered() {
        let names = list(&["app.exe", "app-1.2.0-setup.exe", "app-arm64.exe", "app.dmg", "app-linux.zip", "app.msi"]);
        assert_eq!(candidates(&names), ["app-1.2.0-setup.exe", "app.msi", "app.exe"]);
        let app = custom("x/app", 7, "", "1.2.0", "app-1.2.0-setup.exe", true);
        assert_eq!((app.update[0].as_str(), app.kind), ("app-{v}-setup.exe", Kind::Visible));
    }

    #[test]
    fn a_loose_program_keeps_its_own_name_and_description() {
        let about = "Lightweight Armoury Crate alternative for Asus laptops with nearly the same functionality. Works with ROG.";
        let app = custom("seerge/g-helper", 600_246_354, about, "0.291", "GHelper.exe", false);
        assert_eq!((app.exe.as_str(), app.kind), ("GHelper.exe", Kind::Portable));
        assert_eq!(app.about, "Lightweight Armoury Crate alternative for Asus laptops with nearly the same…");
        let app = custom("x/tool", 7, "", "1.2.0", "tool-1.2.0-x64.exe", false);
        assert_eq!((app.exe.as_str(), app.about.as_str()), ("tool.exe", "x/tool"));
    }

    #[test]
    fn solera_is_not_shared() {
        let me = builtin().into_iter().find(App::is_self).unwrap();
        assert!(me.personal && me.kind == Kind::Portable);
        assert_eq!(builtin().iter().filter(|a| !a.heirs.is_empty()).count(), 1, "solo se admiten mudanzas anunciadas");
    }

    #[test]
    fn aeri_does_not_go_back_to_its_two_point_zero() {
        let app = builtin().into_iter().find(|a| a.id == "aeri").unwrap();
        assert!(app.is_newer("0.4.0", "2.0.3") && app.is_newer("2.0.2", "0.3.4") && !app.is_newer("2.0.3", "0.5.0"));
    }
}
