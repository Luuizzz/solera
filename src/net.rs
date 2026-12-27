//! Conexión con GitHub. Solo HTTPS y solo a las direcciones que da su API.

use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

use serde_json::Value;
use sha2::{Digest, Sha256};
use ureq::Agent;
use ureq::tls::{RootCerts, TlsConfig};

use crate::release::Asset;

const API: &str = "https://api.github.com";
const DOWNLOADS: &str = "https://github.com/";
const MAX_JSON: u64 = 32 << 20;
const MAX_FILE: u64 = 1 << 30;

/// Se dejó a medias porque Solera se cierra. No es un fallo.
pub const CANCELLED: &str = "cancelada";

fn test_api() -> Option<String> {
    if cfg!(feature = "pruebas") { std::env::var("SOLERA_API").ok() } else { None }
}

pub struct Net {
    agent: Agent,
    api: String,
    downloads: String,
}

impl Net {
    pub fn new() -> Self {
        let test = test_api();
        let tls = TlsConfig::builder().root_certs(RootCerts::PlatformVerifier).build();
        let config = Agent::config_builder()
            .https_only(test.is_none())
            .timeout_connect(Some(Duration::from_secs(20)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            .timeout_global(Some(Duration::from_secs(30 * 60)))
            .user_agent(concat!("Solera/", env!("CARGO_PKG_VERSION")))
            .tls_config(tls)
            .build();
        let api = test.clone().unwrap_or_else(|| API.into());
        Self { agent: config.into(), api, downloads: test.unwrap_or_else(|| DOWNLOADS.into()) }
    }

    fn json(&self, path: &str) -> Result<Value, String> {
        let request = self.agent.get(format!("{}{path}", self.api)).header("Accept", "application/vnd.github+json");
        let mut response = request.header("X-GitHub-Api-Version", "2022-11-28").call().map_err(|e| explain(&e))?;
        let text = response.body_mut().with_config().limit(MAX_JSON).read_to_string().map_err(|e| explain(&e))?;
        serde_json::from_str(&text).map_err(|_| t!("GitHub devolvió una respuesta que no se pudo leer.").into())
    }

    /// Por identificador y no por nombre: si el dueño lo abandona y otro ocupa el nombre, no se sigue al nuevo.
    pub fn releases(&self, repo_id: u64) -> Result<Value, String> {
        self.json(&format!("/repositories/{repo_id}/releases?per_page=40"))
    }

    /// Identificador, nombre actual y descripción.
    pub fn repo(&self, repo: &str) -> Result<(u64, String, String), String> {
        let found = self.json(&format!("/repos/{repo}"))?;
        let name = found["full_name"].as_str().unwrap_or(repo).to_owned();
        let about = found["description"].as_str().unwrap_or_default().to_owned();
        found["id"].as_u64().map(|id| (id, name, about)).ok_or_else(|| t!("No encontré ese repositorio.").into())
    }

    /// Descarga en `to`, mientras `progress` devuelva `true`, y borra el archivo si no coincide con el SHA-256 publicado.
    pub fn download(&self, asset: &Asset, to: &Path, progress: impl FnMut(f32) -> bool) -> Result<(), String> {
        let done = self.fetch(asset, to, progress);
        if done.is_err() {
            let _ = std::fs::remove_file(to);
        }
        done
    }

    fn fetch(&self, asset: &Asset, to: &Path, mut progress: impl FnMut(f32) -> bool) -> Result<(), String> {
        let expected = asset.sha256.as_deref().ok_or(t!("GitHub no da el SHA-256 de este archivo."))?;
        if !asset.url.starts_with(&self.downloads) {
            return Err(t!("La descarga no está en github.com.").into());
        }
        if asset.size == 0 || asset.size > MAX_FILE {
            return Err(t!("El tamaño del archivo no es normal.").into());
        }
        let mut response = self.agent.get(&asset.url).call().map_err(|e| explain(&e))?;
        let mut body = response.body_mut().with_config().limit(asset.size + 1).reader();
        let mut file = File::create(to).map_err(|e| tf!("No pude guardar la descarga: {0}", e))?;
        let (mut hash, mut got, mut buffer) = (Sha256::new(), 0_u64, vec![0_u8; 128 << 10]);
        loop {
            let n = body.read(&mut buffer).map_err(|_| t!("La descarga se cortó."))?;
            if n == 0 {
                break;
            }
            got += n as u64;
            hash.update(&buffer[..n]);
            file.write_all(&buffer[..n]).map_err(|e| tf!("No pude guardar la descarga: {0}", e))?;
            if !progress(got as f32 / asset.size as f32) {
                return Err(CANCELLED.into());
            }
        }
        file.sync_all().map_err(|e| tf!("No pude guardar la descarga: {0}", e))?;
        if got != asset.size {
            return Err(t!("La descarga llegó incompleta.").into());
        }
        if hex(&hash.finalize()) != expected {
            return Err(t!("El SHA-256 no coincide con el publicado. Borré la descarga.").into());
        }
        Ok(())
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn sha256(path: &Path) -> std::io::Result<String> {
    let mut hash = Sha256::new();
    std::io::copy(&mut File::open(path)?, &mut hash)?;
    Ok(hex(&hash.finalize()))
}

fn explain(error: &ureq::Error) -> String {
    match error {
        ureq::Error::StatusCode(403 | 429) => t!("GitHub limitó las consultas. Solera lo intentará más tarde.").into(),
        ureq::Error::StatusCode(404) => t!("GitHub no encuentra el repositorio o el archivo.").into(),
        ureq::Error::StatusCode(code) => tf!("GitHub respondió con el error {0}.", code),
        ureq::Error::HostNotFound | ureq::Error::ConnectionFailed => t!("No hay conexión con GitHub.").into(),
        ureq::Error::Timeout(_) => t!("GitHub tardó demasiado en responder.").into(),
        other if other.to_string().contains("certificate") => {
            t!("Windows no pudo comprobar que sea GitHub. Puede ser un antivirus o la red.").into()
        }
        other => tf!("No se pudo conectar con GitHub: {0}", other),
    }
}
