//! Lectura de los releases que devuelve la API de GitHub.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::catalog::App;
use crate::version;

pub const DAY: i64 = 86_400;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
    /// SHA-256 que calcula GitHub al subir el archivo. Sin él no se instala.
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    pub version: String,
    pub page: String,
    /// Desde cuándo cuenta la espera: la publicación o, si es posterior, la subida del archivo.
    pub since: i64,
    /// Archivo con el que se actualiza.
    pub update: Option<Asset>,
    /// Archivo con el que se instala por primera vez.
    pub fresh: Option<Asset>,
    /// Archivo para una copia portátil.
    pub portable: Option<Asset>,
    /// Por qué no se debe instalar.
    pub blocked: Option<String>,
}

/// Para qué se quiere el archivo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    Fresh,
    Installed,
    Portable,
}

impl Release {
    pub fn asset(&self, form: Form) -> Option<&Asset> {
        match form {
            Form::Fresh => self.fresh.as_ref(),
            Form::Installed => self.update.as_ref(),
            Form::Portable => self.portable.as_ref(),
        }
    }

    pub fn assets(&self) -> impl Iterator<Item = &Asset> {
        [&self.update, &self.fresh, &self.portable].into_iter().flatten()
    }
}

/// Fecha «2026-12-26T19:12:31Z» en segundos desde 1970.
pub fn parse_time(text: &str) -> Option<i64> {
    let text = text.strip_suffix('Z')?;
    let (date, time) = text.split_once('T')?;
    let three = |text: &str, by: char| {
        let mut parts = text.splitn(3, by).map(|n| n.split('.').next().and_then(|n| n.parse::<i64>().ok()));
        Some([parts.next()??, parts.next()??, parts.next()??])
    };
    let ([y, m, d], [h, min, s]) = (three(date, '-')?, three(time, ':')?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || h > 23 || min > 59 || s > 60 {
        return None;
    }
    // Días civiles desde 1970 con el año empezando en marzo.
    let y = if m <= 2 { y - 1 } else { y };
    let (era, yoe) = (y.div_euclid(400), y.rem_euclid(400));
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    Some(days * DAY + h * 3600 + min * 60 + s)
}

/// Compara con un nombre que puede llevar `{v}` en el lugar de la versión.
fn matches(pattern: &str, version: &str, name: &str) -> bool {
    pattern.replace("{v}", version).eq_ignore_ascii_case(name)
}

fn find(assets: &[(Asset, i64)], patterns: &[String], version: &str) -> Option<(Asset, i64)> {
    patterns.iter().find_map(|p| assets.iter().find(|(a, _)| matches(p, version, &a.name))).cloned()
}

fn asset(value: &Value) -> Option<(Asset, i64)> {
    let sha256 = value["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).map(str::to_ascii_lowercase);
    let sha256 = sha256.filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()));
    let (name, url) = (value["name"].as_str()?.to_owned(), value["browser_download_url"].as_str()?.to_owned());
    let created = value["created_at"].as_str().and_then(parse_time)?;
    Some((Asset { name, url, size: value["size"].as_u64()?, sha256 }, created))
}

/// Nombres de los archivos de un release, para elegir uno al añadir una app.
pub fn asset_names(release: &Value) -> Vec<String> {
    release["assets"].as_array().into_iter().flatten().filter_map(|a| a["name"].as_str().map(str::to_owned)).collect()
}

pub fn is_stable(release: &Value) -> bool {
    let tag = release["tag_name"].as_str().unwrap_or_default();
    release["draft"] == false && release["prerelease"] == false && !version::is_pre(tag)
}

/// Solo versiones estables con fecha. Un release sin fecha no se puede hacer esperar, así que no cuenta.
pub fn read(app: &App, list: &Value) -> Option<Vec<Release>> {
    let stable = list.as_array()?.iter().filter(|r| is_stable(r));
    let read = stable.filter_map(|r| {
        let version = version::clean(r["tag_name"].as_str()?).to_owned();
        let published = parse_time(r["published_at"].as_str()?)?;
        let assets: Vec<_> = r["assets"].as_array()?.iter().filter_map(asset).collect();
        let update = find(&assets, &app.update, &version);
        let fresh = if app.fresh.is_empty() { update.clone() } else { find(&assets, &app.fresh, &version) };
        let portable = find(&assets, &app.portable, &version);
        let uploaded = [&update, &fresh, &portable].into_iter().flatten().map(|(_, at)| *at).max().unwrap_or(published);
        let page = r["html_url"].as_str().unwrap_or_default().to_owned();
        let [update, fresh, portable] = [update, fresh, portable].map(|a| a.map(|a| a.0));
        Some(Release { version, page, since: published.max(uploaded), update, fresh, portable, blocked: None })
    });
    Some(read.collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog;
    use serde_json::json;

    #[test]
    fn dates_are_read() {
        assert_eq!(parse_time("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_time("2000-02-29T12:00:00Z"), Some(951_825_600));
        assert_eq!(parse_time("2026-12-26T19:12:31Z"), Some(1_798_312_351));
        assert_eq!(parse_time("ayer"), None);
    }

    fn release(tag: &str, pre: bool, name: &str, uploaded: &str) -> Value {
        json!({"tag_name": tag, "draft": false, "prerelease": pre, "published_at": "2026-12-01T00:00:00Z",
            "html_url": format!("https://github.com/grapedjuice/ytm-rs/releases/tag/{tag}"),
            "assets": [{"name": name, "size": 3, "created_at": uploaded, "digest": format!("sha256:{}", "A".repeat(64)),
                "browser_download_url": format!("https://github.com/x/{name}")}]})
    }

    #[test]
    fn only_stable_releases_with_the_right_file() {
        let app = catalog::builtin().into_iter().find(|a| a.id == "aeri").unwrap();
        let list = json!([
            release("v0.5.0", false, "aeri-setup-0.5.0.exe", "2026-12-01T00:00:00Z"),
            release("v0.4.0", false, "ytm-rs-setup-0.4.0.exe", "2026-12-04T00:00:00Z"),
            release("v0.4.2", false, "aeri-setup-0.4.2-arm64.exe", "2026-12-01T00:00:00Z"),
            release("v0.5.1-nightly.20261226", true, "aeri-setup-0.5.1.exe", "2026-12-01T00:00:00Z"),
        ]);
        let read = read(&app, &list).unwrap();
        assert_eq!(read.iter().map(|r| r.version.as_str()).collect::<Vec<_>>(), ["0.5.0", "0.4.0", "0.4.2"]);
        assert_eq!(read[0].update.as_ref().unwrap().sha256.as_deref(), Some("a".repeat(64).as_str()));
        assert!(read[2].update.is_none(), "el de ARM no sirve");
        assert_eq!(read[1].since - read[0].since, 3 * DAY, "un archivo subido después reinicia la espera");
    }
}
