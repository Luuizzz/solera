//! Idiomas. El texto en español del código es la clave: `t!("Abrir")`, `tf!("La {0} salió {1}", version, when)`.
//! Cada idioma es un archivo de `assets/lang`. Las pruebas comprueban que no falte ni sobre ninguno.

use std::collections::BTreeMap;
use std::fmt::Display;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[repr(u8)]
pub enum Language {
    /// El de Windows, o inglés si no está.
    #[default]
    Auto,
    Es,
    En,
    Pt,
    Fr,
}

impl Language {
    pub const ALL: [Self; 5] = [Self::Auto, Self::Es, Self::En, Self::Pt, Self::Fr];

    /// Cada idioma se nombra en su propia lengua, para encontrarlo aunque no se entienda el actual.
    pub fn name(self) -> &'static str {
        match self {
            Self::Auto => text("El de Windows"),
            Self::Es => "Español",
            Self::En => "English",
            Self::Pt => "Português",
            Self::Fr => "Français",
        }
    }

    fn real(self) -> Self {
        if self == Self::Auto { system() } else { self }
    }
}

#[cfg(windows)]
fn system() -> Language {
    // SAFETY: no recibe argumentos.
    let id = unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() };
    // Los diez bits bajos son el idioma y el resto la región.
    match id & 0x3ff {
        0x0a => Language::Es,
        0x16 => Language::Pt,
        0x0c => Language::Fr,
        _ => Language::En,
    }
}

#[cfg(not(windows))]
fn system() -> Language {
    Language::Es
}

/// Hasta que se elige uno, y en las pruebas, español.
static CURRENT: AtomicU8 = AtomicU8::new(Language::Es as u8);

pub fn set(language: Language) {
    CURRENT.store(language.real() as u8, Ordering::Relaxed);
}

type Table = BTreeMap<String, String>;

fn tables() -> &'static [(Language, Table); 3] {
    static TABLES: OnceLock<[(Language, Table); 3]> = OnceLock::new();
    TABLES.get_or_init(|| {
        [
            (Language::En, include_str!("../assets/lang/en.json")),
            (Language::Pt, include_str!("../assets/lang/pt.json")),
            (Language::Fr, include_str!("../assets/lang/fr.json")),
        ]
        .map(|(language, json)| (language, serde_json::from_str(json).unwrap_or_default()))
    })
}

/// Lo que no está traducido, como la descripción de un proyecto, se devuelve igual.
pub fn text(key: &str) -> &str {
    let current = CURRENT.load(Ordering::Relaxed);
    let table = tables().iter().find(|(language, _)| *language as u8 == current);
    table.and_then(|(_, table)| table.get(key)).map_or(key, String::as_str)
}

/// Pone cada valor en su `{n}`. Lo que traiga un valor no se vuelve a interpretar.
pub fn fill(template: &str, values: &[&dyn Display]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(at) = rest.find('{') {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        let slot = tail.find('}').and_then(|end| Some((values.get(tail[1..end].parse::<usize>().ok()?)?, end)));
        match slot {
            Some((value, end)) => {
                out.push_str(&value.to_string());
                rest = &tail[end + 1..];
            }
            None => {
                out.push('{');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[macro_export]
macro_rules! t {
    ($text:literal) => {
        $crate::i18n::text($text)
    };
}

#[macro_export]
macro_rules! tf {
    ($text:literal, $($value:expr),+ $(,)?) => {
        $crate::i18n::fill($crate::i18n::text($text), &[$(&$value as &dyn std::fmt::Display),+])
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// Textos de `t!`, `tf!` y `text(` en el código, más las descripciones de las apps incluidas.
    fn keys() -> BTreeSet<String> {
        let mut keys: BTreeSet<_> = crate::catalog::builtin().into_iter().map(|a| a.about).collect();
        for file in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/src")).unwrap() {
            let code = std::fs::read_to_string(file.unwrap().path()).unwrap();
            let code = code.split("#[cfg(test)]\nmod ").next().unwrap();
            let code: String = code.lines().filter(|l| !l.trim_start().starts_with("//")).map(|l| format!("{l}\n")).collect();
            for mark in ["t!(", "tf!(", "text("] {
                for (at, _) in code.match_indices(mark) {
                    let before = code[..at].chars().next_back();
                    let rest = code[at + mark.len()..].trim_start();
                    let own = mark != "text(" || code[..at].ends_with("=> ");
                    if own
                        && !before.is_some_and(|c| c.is_alphanumeric() || c == '_')
                        && let Some(text) = rest.strip_prefix('"')
                    {
                        keys.insert(text[..text.find('"').unwrap()].replace("\\n", "\n"));
                    }
                }
            }
        }
        keys
    }

    fn slots(text: &str) -> BTreeSet<&str> {
        text.split('{').skip(1).filter_map(|t| t.split_once('}')).map(|t| t.0).collect()
    }

    #[test]
    fn every_language_is_complete() {
        let keys = keys();
        assert!(keys.len() > 100, "{}", keys.len());
        for (language, table) in tables() {
            let have: BTreeSet<_> = table.keys().cloned().collect();
            let missing: Vec<_> = keys.difference(&have).collect();
            let extra: Vec<_> = have.difference(&keys).collect();
            assert!(missing.is_empty() && extra.is_empty(), "{language:?}\nfaltan {missing:#?}\nsobran {extra:#?}");
            for (key, text) in table {
                assert_eq!(slots(key), slots(text), "{language:?}: {key}");
                assert!(!text.trim().is_empty() && !text.contains('—'), "{language:?}: {key}");
            }
        }
    }

    #[test]
    fn values_are_not_read_as_templates() {
        assert_eq!(fill("{1} y {0}, {5} {x}", &[&"{1}", &2]), "2 y {1}, {5} {x}");
    }
}
