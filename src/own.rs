//! Apagar la actualización propia de cada app en su archivo de ajustes.
//! Solo se cambia ese valor: el resto del archivo, comentarios incluidos, queda igual.

use std::path::{Path, PathBuf};
use std::{fs, io};

const KEY: &str = "auto_update";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    /// `auto_update = true`
    Toml,
    /// Objeto con comentarios: `"auto_update": true`
    Json,
    /// Mapa de textos de eframe: `"auto_update": "1"`
    Texts,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Own {
    path: PathBuf,
    format: Format,
    /// La app reescribe el archivo al cerrarse, así que solo se toca cerrada.
    pub closed_only: bool,
}

/// `root` es la carpeta de una copia portable, que guarda sus ajustes al lado.
pub fn of(id: &str, root: Option<&Path>) -> Option<Own> {
    let roaming = || std::env::var_os("APPDATA").map(PathBuf::from);
    let (path, format) = match (id, root) {
        ("rustyfiles", Some(root)) => (root.join("data").join("settings.toml"), Format::Toml),
        ("rustyfiles", None) => (roaming()?.join("rustyfiles").join("settings.toml"), Format::Toml),
        ("aeri", Some(root)) => (root.join("data").join("app.ron"), Format::Texts),
        ("aeri", None) => (roaming()?.join("ytm-rs").join("data").join("app.ron"), Format::Texts),
        ("zed", None) => (roaming()?.join("Zed").join("settings.json"), Format::Json),
        _ => return None,
    };
    Some(Own { path, format, closed_only: format != Format::Json })
}

impl Own {
    /// `Some(true)` si la app se actualiza sola. `None` si no se puede saber.
    pub fn is_on(&self) -> Option<bool> {
        match fs::read_to_string(&self.path) {
            Ok(text) => state(&text, self.format),
            // Zed sin archivo de ajustes usa los de fábrica.
            Err(e) if e.kind() == io::ErrorKind::NotFound && self.format == Format::Json => Some(true),
            Err(_) => None,
        }
    }

    pub fn set(&self, on: bool) -> Result<(), String> {
        let text = match fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound && self.format == Format::Json => "{\n}\n".into(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(t!("Ábrela una vez para que cree sus ajustes.").into()),
            Err(e) => return Err(tf!("No pude leer sus ajustes: {0}", e)),
        };
        let new = edit(&text, self.format, on).filter(|new| state(new, self.format) == Some(on));
        let new = new.ok_or(t!("No entiendo su archivo de ajustes, así que no lo toqué."))?;
        let failed = |e: io::Error| tf!("No pude cambiar sus ajustes: {0}", e);
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir).map_err(failed)?;
        }
        if self.path.exists() {
            fs::copy(&self.path, beside(&self.path, "solera-copia")).map_err(failed)?;
        }
        let temp = beside(&self.path, "solera-nuevo");
        fs::write(&temp, new).and_then(|()| fs::rename(&temp, &self.path)).map_err(failed)
    }
}

fn beside(path: &Path, extension: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(".");
    name.push(extension);
    path.with_file_name(name)
}

fn state(text: &str, format: Format) -> Option<bool> {
    let value = match format {
        Format::Toml => toml_line(text).map(|(from, to)| &text[from..to]),
        _ => scan(text)?.value.map(|(from, to)| &text[from..to]),
    };
    match value.map(str::trim) {
        None | Some("true" | "\"1\"") => Some(true),
        Some("false" | "\"0\"") => Some(false),
        _ => None,
    }
}

fn edit(text: &str, format: Format, on: bool) -> Option<String> {
    let value = match (format, on) {
        (Format::Texts, true) => "\"1\"",
        (Format::Texts, false) => "\"0\"",
        (_, true) => "true",
        (_, false) => "false",
    };
    let put = |from: usize, to: usize, new: &str| format!("{}{new}{}", &text[..from], &text[to..]);
    if format == Format::Toml {
        let start = if text.starts_with('\u{feff}') { 3 } else { 0 };
        return Some(match toml_line(text) {
            Some((from, to)) => put(from, to, value),
            None => put(start, start, &format!("{KEY} = {value}\n")),
        });
    }
    let found = scan(text)?;
    Some(match found.value {
        Some((from, to)) => put(from, to, value),
        None => put(found.open, found.open, &format!("\n  \"{KEY}\": {value}{}", if found.empty { "" } else { "," })),
    })
}

/// Posición del valor en la parte inicial del archivo, antes de la primera tabla.
fn toml_line(text: &str) -> Option<(usize, usize)> {
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        if line.starts_with('[') {
            return None;
        }
        let rest = line.trim_start_matches('\u{feff}').strip_prefix(KEY).map(str::trim_start);
        if let Some(value) = rest.and_then(|r| r.strip_prefix('=')) {
            let from = at + line.len() - value.trim_start().len();
            let value = value.split('#').next().unwrap_or(value).trim();
            return Some((from, from + value.len()));
        }
        at += line.len();
    }
    None
}

struct Scan {
    /// Justo después de la llave que abre.
    open: usize,
    value: Option<(usize, usize)>,
    empty: bool,
}

/// Recorre un objeto de claves entre comillas sin confundir comentarios, textos ni objetos interiores.
fn scan(text: &str) -> Option<Scan> {
    let bytes = text.as_bytes();
    let (mut i, mut depth, mut open, mut empty) = (0, 0_i32, None, true);
    let (mut last, mut value_from, mut value) = (None::<&str>, None, None);
    let mut end = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                i += text[i..].find('\n').unwrap_or(text.len() - i);
                continue;
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i += text[i..].find("*/")? + 2;
                continue;
            }
            b'"' => {
                let from = i + 1;
                i = from;
                while *bytes.get(i)? != b'"' {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
                if depth == 1 && value_from.is_none() {
                    last = text.get(from..i);
                }
                empty = false;
                end = i + 1;
            }
            // Los textos sin escapar de RON no los escribe eframe.
            b'r' if matches!(bytes.get(i + 1), Some(b'#' | b'"')) => return None,
            b'{' | b'[' | b'(' => {
                depth += 1;
                if depth == 1 {
                    if bytes[i] != b'{' || open.is_some() {
                        return None;
                    }
                    open = Some(i + 1);
                }
                end = i + 1;
            }
            c @ (b'}' | b']' | b')' | b',') => {
                if depth == 1 && value.is_none() && last == Some(KEY) {
                    value = value_from.map(|from| (from, end));
                }
                if depth == 1 {
                    (last, value_from) = (None, None);
                }
                if c != b',' {
                    depth -= 1;
                }
                end = i + 1;
            }
            b':' if depth == 1 && value_from.is_none() => {
                last?;
                value_from = Some(i + 1 + text[i + 1..].len() - text[i + 1..].trim_start().len());
            }
            c if !c.is_ascii_whitespace() => {
                if depth == 0 && i > 0 && open.is_none() && c < 128 {
                    return None;
                }
                end = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    (depth == 0).then_some(Scan { open: open?, value, empty })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn off(text: &str, format: Format) -> String {
        let new = edit(text, format, false).expect("se entiende");
        assert_eq!(state(&new, format), Some(false), "{new}");
        assert_eq!(state(&edit(&new, format, true).unwrap(), format), Some(true));
        new
    }

    #[test]
    fn zed_keeps_comments_and_inner_objects() {
        let text = "// Zed \"auto_update\": true\n{\n  // tema\n  \"theme\": \"a { b\", /* , */\n  \"x\": { \"auto_update\": true },\n  \"tab_size\": 2,\n}\n";
        assert_eq!(state(text, Format::Json), Some(true));
        assert_eq!(off(text, Format::Json), text.replacen("\n{", "\n{\n  \"auto_update\": false,", 1));
        let text = "{ \"auto_update\": true, // sí\n \"a\": 1 }";
        assert_eq!(off(text, Format::Json), text.replace("true", "false"));
        assert_eq!(off("{\n}\n", Format::Json), "{\n  \"auto_update\": false\n}\n");
    }

    #[test]
    fn aeri_is_a_map_of_texts() {
        let text = r#"{"theme":"x","json":"{\"auto_update\":\"1\"}","auto_update":"1","volume":"0.5"}"#;
        assert_eq!(
            off(text, Format::Texts),
            r#"{"theme":"x","json":"{\"auto_update\":\"1\"}","auto_update":"0","volume":"0.5"}"#
        );
        assert!(off("{\n    \"a\": \"b\",\n}", Format::Texts).contains("\"auto_update\": \"0\","));
    }

    #[test]
    fn rustyfiles_only_changes_its_top_level_key() {
        let text = "addons_auto_update = true\nauto_update = true # nota\n\n[x]\nauto_update = true\n";
        assert_eq!(off(text, Format::Toml), "addons_auto_update = true\nauto_update = false # nota\n\n[x]\nauto_update = true\n");
        assert_eq!(
            off("a = 1\n[x]\nauto_update = true\n", Format::Toml),
            "auto_update = false\na = 1\n[x]\nauto_update = true\n"
        );
    }

    #[test]
    fn what_is_not_understood_is_left_alone() {
        for text in ["", "[1]", "{\"a\": 1", "{\"a\": \"b}", "hola {}", "{\"a\": r#\"x\"#}"] {
            assert!(edit(text, Format::Json, false).is_none(), "{text}");
        }
        assert_eq!(state("{\"auto_update\": \"tal vez\"}", Format::Json), None);
    }

    #[test]
    fn writes_a_copy_first() {
        let dir = std::env::temp_dir().join(format!("solera-own-{}", std::process::id()));
        fs::create_dir_all(dir.join("data")).unwrap();
        let path = dir.join("data").join("settings.toml");
        fs::write(&path, "auto_update = true\n").unwrap();
        let own = of("rustyfiles", Some(&dir)).unwrap();
        assert_eq!(own.is_on(), Some(true));
        own.set(false).unwrap();
        assert_eq!(
            (own.is_on(), fs::read_to_string(beside(&path, "solera-copia")).unwrap()),
            (Some(false), "auto_update = true\n".into())
        );
        fs::remove_dir_all(dir).unwrap();
        assert!(own.set(false).is_err(), "sin ajustes no se inventan");
    }
}
